//! `resources.toml`: which names are counted or weighted, and their capacity.
//!
//! A name that is not declared is exclusive, as every lock always was. The file
//! lives in the lock directory so that every agent on the machine reads the same
//! one. Where there is no file at all, the built-in table below applies, so a
//! machine that was never set up still protects its memory and its CPUs.
//!
//! `cpu` is the one resource whose capacity depends on the machine: `capacity =
//! "auto"` is its logical CPUs less `reserve` (4 unless given) kept back as whole
//! cores, or `reserved = "0-3"` names the CPUs kept back (`cpu.rs`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::cpu::{self, CPU, Reserve, Topology};

/// The file, inside the lock directory.
pub const RESOURCES_FILE: &str = "resources.toml";

/// Where tests and the unusual machine point the memory reading. Not a knob an
/// agent has any reason to set.
pub const MEMINFO_ENV: &str = "VYBELOG_MEMINFO";

/// One declared resource, as resolved for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// How many units there are: slots, guests, GB, CPUs.
    pub capacity: u32,
    /// What a unit is, for display.
    pub unit: String,
    /// Also require MemAvailable of at least `weight + reserve` GB when granting.
    pub check_available: bool,
    /// GB kept back from `check_available`; for `cpu`, how many CPUs are kept back.
    pub reserve: u32,
    /// `cpu` only: the CPUs grants are made from, lowest first. Empty for the rest.
    pub cpus: Vec<u32>,
    /// `cpu` only: the CPUs never granted, lowest first.
    pub reserved: Vec<u32>,
    /// `cpu` only: no new grant while the CPU package reads this many degrees or more;
    /// 0 is no gate.
    pub max_temp_c: u32,
    /// `cpu` only: how the machine's CPUs pair into cores, for choosing whole cores.
    pub topology: Option<Topology>,
}

/// `capacity = 48` or, for `cpu`, `capacity = "auto"`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Capacity {
    Units(u32),
    Word(String),
}

/// A table of `resources.toml` as written, before it is resolved for the machine.
#[derive(Debug, Clone, Deserialize)]
struct Declared {
    capacity: Capacity,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    check_available: bool,
    #[serde(default)]
    reserve: Option<u32>,
    /// `cpu` only: the reserved CPUs by name, a kernel CPU list (`"0-3"`).
    #[serde(default)]
    reserved: Option<String>,
    #[serde(default)]
    max_temp_c: Option<u32>,
}

impl Declared {
    fn resolve(self, name: &str, topo: &Topology) -> Result<Resource, String> {
        if name == CPU {
            return self.resolve_cpu(topo);
        }
        for (given, key) in [
            (self.reserved.is_some(), "reserved"),
            (self.max_temp_c.is_some(), "max_temp_c"),
        ] {
            if given {
                return Err(format!(
                    "resources.toml: `{name}`: `{key}` is for `cpu` only"
                ));
            }
        }
        let capacity = match self.capacity {
            Capacity::Units(0) => return Err(format!("resources.toml: `{name}` has capacity 0")),
            Capacity::Units(n) => n,
            Capacity::Word(w) => {
                return Err(format!(
                    "resources.toml: `{name}` has capacity \"{w}\"; only `cpu` takes \"auto\", \
                     every other capacity is a number"
                ));
            }
        };
        Ok(Resource {
            capacity,
            unit: self.unit.unwrap_or_default(),
            check_available: self.check_available,
            reserve: self.reserve.unwrap_or(0),
            cpus: Vec::new(),
            reserved: Vec::new(),
            max_temp_c: 0,
            topology: None,
        })
    }

    fn resolve_cpu(self, topo: &Topology) -> Result<Resource, String> {
        let capacity = match self.capacity {
            Capacity::Units(0) => return Err("resources.toml: `cpu` has capacity 0".to_owned()),
            Capacity::Units(n) => Some(n),
            Capacity::Word(w) if w == "auto" => None,
            Capacity::Word(w) => {
                return Err(format!(
                    "resources.toml: `cpu` has capacity \"{w}\"; give \"auto\" or a number"
                ));
            }
        };
        if self.check_available {
            return Err("resources.toml: `cpu`: `check_available` is for `memory` only".to_owned());
        }
        let reserve = match (self.reserve, self.reserved) {
            (Some(_), Some(_)) => {
                return Err(
                    "resources.toml: `cpu`: give `reserve` (how many) or `reserved` \
                            (which), not both"
                        .to_owned(),
                );
            }
            (_, Some(list)) => Reserve::Cpus(cpu::parse_list(&list).ok_or_else(|| {
                format!("resources.toml: `cpu`: `reserved = \"{list}\"` is not a CPU list")
            })?),
            (r, None) => Reserve::Count(r.unwrap_or(cpu::DEFAULT_RESERVE)),
        };
        let pool = cpu::pool(topo, capacity, &reserve)
            .map_err(|e| format!("resources.toml: `cpu`: {e}"))?;
        Ok(Resource {
            capacity: u32::try_from(pool.cpus.len()).unwrap_or(u32::MAX),
            unit: self.unit.unwrap_or_else(|| "CPU".to_owned()),
            check_available: false,
            reserve: u32::try_from(pool.reserved.len()).unwrap_or(u32::MAX),
            cpus: pool.cpus,
            reserved: pool.reserved,
            max_temp_c: self.max_temp_c.unwrap_or(cpu::DEFAULT_MAX_TEMP_C),
            topology: Some(topo.clone()),
        })
    }
}

/// The declared resources.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resources {
    map: BTreeMap<String, Resource>,
}

/// [`Resources::builtin`] as the text of a `resources.toml`: where an edit of the
/// table starts when there is no file, since a file replaces the built-in table
/// whole. A test holds the two to the same table.
pub const BUILTIN_TOML: &str = "\
# The lock table (docs/06 §5). A file replaces the built-in table whole:
# what it does not declare is not counted.

[memory]
capacity = 48
unit = \"GB\"
check_available = true
reserve = 4

[vm]
capacity = 8
unit = \"guest\"

[android-emulator]
capacity = 1

[cpu]
capacity = \"auto\"
";

impl Resources {
    /// The table a machine with no `resources.toml` gets: 48 GB of memory
    /// checked against MemAvailable, 8 VM guests, one emulator, and this machine's
    /// CPUs less 4 kept back, as whole cores.
    #[must_use]
    pub fn builtin() -> Self {
        Self::builtin_for(&Topology::read())
    }

    /// [`Self::builtin`] for a machine of this topology.
    #[must_use]
    pub fn builtin_for(topo: &Topology) -> Self {
        let declare = |capacity, unit: &str, check_available, reserve| Declared {
            capacity: Capacity::Units(capacity),
            unit: Some(unit.to_owned()),
            check_available,
            reserve: Some(reserve),
            reserved: None,
            max_temp_c: None,
        };
        let cpu = Declared {
            capacity: Capacity::Word("auto".to_owned()),
            unit: None,
            check_available: false,
            reserve: None,
            reserved: None,
            max_temp_c: None,
        };
        let mut map = BTreeMap::new();
        for (name, d) in [
            ("memory", declare(48, "GB", true, 4)),
            ("vm", declare(8, "guest", false, 0)),
            ("android-emulator", declare(1, "", false, 0)),
            (CPU, cpu),
        ] {
            // Every built-in entry resolves on any machine: the pool keeps one CPU.
            if let Ok(r) = d.resolve(name, topo) {
                map.insert(name.to_owned(), r);
            }
        }
        Self { map }
    }

    /// Parse the text of a `resources.toml`, resolving `cpu` against this machine.
    ///
    /// # Errors
    ///
    /// A message naming what is wrong, when the text is not TOML, a capacity
    /// is zero, or a key does not belong to its resource.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_for(text, &Topology::read())
    }

    /// [`Self::parse`] for a machine of this topology.
    ///
    /// # Errors
    ///
    /// As [`Self::parse`].
    pub fn parse_for(text: &str, topo: &Topology) -> Result<Self, String> {
        let declared: BTreeMap<String, Declared> =
            toml::from_str(text).map_err(|e| format!("resources.toml: {e}"))?;
        let map = declared
            .into_iter()
            .map(|(name, d)| d.resolve(&name, topo).map(|r| (name, r)))
            .collect::<Result<_, _>>()?;
        Ok(Self { map })
    }

    /// Read `resources.toml` from a lock directory: the built-in table where
    /// there is no file, and an error where there is one that does not parse
    /// (a half-read file must not silently turn a weighted lock exclusive).
    ///
    /// # Errors
    ///
    /// The parse message, or the I/O error, as text.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(RESOURCES_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::builtin()),
            Err(e) => Err(format!("reading {}: {e}", path.display())),
        }
    }

    /// The declaration of `name`, if it is counted or weighted.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Resource> {
        self.map.get(name)
    }

    /// Every declared resource, by name.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Resource)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// The table as resolved for this machine, a line per resource, for `vybelog lock
    /// check` and the settings screen (docs/08 §5.3).
    #[must_use]
    pub fn describe(&self) -> Vec<String> {
        self.entries()
            .map(|(name, r)| {
                let unit = if r.unit.is_empty() { String::new() } else { format!(" {}", r.unit) };
                if name == CPU {
                    let gate = if r.max_temp_c == 0 {
                        "no heat gate".to_owned()
                    } else {
                        format!("no new grant at {} °C or more", r.max_temp_c)
                    };
                    format!(
                        "cpu: {} CPUs in the pool ({}), kept back {}; {gate}",
                        r.capacity,
                        crate::cpu::format_list(&r.cpus),
                        crate::cpu::format_list(&r.reserved)
                    )
                } else if r.check_available {
                    format!(
                        "{name}: capacity {}{unit}, granted only while MemAvailable is at least the weight plus {}{unit}",
                        r.capacity, r.reserve
                    )
                } else {
                    format!("{name}: capacity {}{unit}", r.capacity)
                }
            })
            .collect()
    }
}

/// `MemAvailable` in GiB, from `/proc/meminfo` or the file `VYBELOG_MEMINFO`
/// names. `None` where it cannot be read.
#[must_use]
pub fn mem_available_gib() -> Option<f64> {
    let path =
        std::env::var_os(MEMINFO_ENV).map_or_else(|| PathBuf::from("/proc/meminfo"), PathBuf::from);
    parse_mem_available_gib(&fs::read_to_string(path).ok()?)
}

/// The `MemAvailable` line of a meminfo text, in GiB.
#[must_use]
pub(crate) fn parse_mem_available_gib(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0 / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_file() {
        let r = Resources::parse(
            "[memory]\ncapacity = 48 # GB\nunit = \"GB\"\ncheck_available = true\nreserve = 4\n\
             [android-emulator]\ncapacity = 1\n",
        )
        .expect("parses");
        assert_eq!(r.get("memory").map(|m| m.capacity), Some(48));
        assert!(r.get("memory").is_some_and(|m| m.check_available));
        assert_eq!(r.get("android-emulator").map(|m| m.reserve), Some(0));
        assert!(r.get("build").is_none());
        assert!(Resources::parse("[x]\ncapacity = 0\n").is_err());
    }

    fn laptop() -> Topology {
        Topology::from_cores((0..8).map(|c| vec![c, c + 8]).collect())
    }

    #[test]
    fn the_builtin_text_is_the_builtin_table() {
        let from_text =
            Resources::parse_for(BUILTIN_TOML, &laptop()).expect("the built-in text parses");
        assert_eq!(
            from_text.describe(),
            Resources::builtin_for(&laptop()).describe()
        );
    }

    #[test]
    fn the_builtin_cpu_is_the_machine_less_four_whole_cores() {
        let r = Resources::builtin_for(&laptop());
        let cpu = r.get("cpu").expect("cpu is built in");
        assert_eq!(cpu.capacity, 12);
        assert_eq!(cpu::format_list(&cpu.cpus), "2-7,10-15");
        assert_eq!(cpu.reserved, vec![0, 1, 8, 9]);
        assert_eq!(
            (cpu.reserve, cpu.max_temp_c, cpu.unit.as_str()),
            (4, 100, "CPU")
        );
        // Memory is unchanged.
        assert_eq!(
            r.get("memory").map(|m| (m.capacity, m.reserve)),
            Some((48, 4))
        );
        // A two-CPU machine keeps one back and grants one.
        let small = Resources::builtin_for(&Topology::flat(2));
        assert_eq!(small.get("cpu").map(|c| c.cpus.clone()), Some(vec![1]));
    }

    #[test]
    fn cpu_is_declared_by_auto_a_number_a_reserve_or_named_cpus() {
        let t = laptop();
        let get = |text: &str| Resources::parse_for(text, &t).map(|r| r.get("cpu").cloned());
        let c = get("[cpu]\ncapacity = \"auto\"\nreserve = 2\nmax_temp_c = 85\n")
            .expect("parses")
            .expect("cpu");
        assert_eq!((c.capacity, c.max_temp_c), (14, 85));
        assert_eq!(c.reserved, vec![0, 8]);
        let c = get("[cpu]\ncapacity = 6\n").expect("parses").expect("cpu");
        assert_eq!(cpu::format_list(&c.cpus), "5-7,13-15");
        let c = get("[cpu]\ncapacity = \"auto\"\nreserved = \"0-3\"\n")
            .expect("parses")
            .expect("cpu");
        assert_eq!(cpu::format_list(&c.cpus), "4-15");
        assert_eq!(c.reserve, 4);
        for bad in [
            "[cpu]\ncapacity = \"lots\"\n",
            "[cpu]\ncapacity = 0\n",
            "[cpu]\ncapacity = \"auto\"\nreserve = 2\nreserved = \"0,8\"\n",
            "[cpu]\ncapacity = \"auto\"\nreserved = \"0-x\"\n",
            "[cpu]\ncapacity = \"auto\"\nreserved = \"0-15\"\n",
            "[cpu]\ncapacity = \"auto\"\ncheck_available = true\n",
            "[memory]\ncapacity = \"auto\"\n",
            "[memory]\ncapacity = 48\nmax_temp_c = 90\n",
            "[vm]\ncapacity = 8\nreserved = \"1\"\n",
        ] {
            assert!(get(bad).is_err(), "accepted: {bad}");
        }
        // A file that declares no `cpu` has none: the file is the whole truth.
        assert_eq!(get("[memory]\ncapacity = 48\n").expect("parses"), None);
    }

    #[test]
    fn meminfo_is_read_in_gib() {
        let text = "MemTotal: 65011712 kB\nMemAvailable:   10485760 kB\n";
        assert_eq!(parse_mem_available_gib(text), Some(10.0));
        assert_eq!(parse_mem_available_gib("MemTotal: 1 kB\n"), None);
    }
}

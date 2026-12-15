//! The `cpu` resource (docs/03 §3.13): which CPUs the machine has and how they pair into
//! physical cores, which of them are kept back for everything these locks do not cover,
//! which CPUs a grant takes, how busy the machine is measured to be, and how hot its
//! package runs.
//!
//! Admission counts *measured* idle CPUs as well as the claims, so that load outside these
//! locks (another lock's own budget, the user's own work) is respected the way `memory`
//! already respects MemAvailable; a heat gate holds new grants; and a claim is judged by a
//! kernel lock rather than a pid (see `hold`). Running jobs are never paused: a stopped
//! suite, cluster or guest fails on its own timeouts.
//!
//! Everything read from the machine has a seam for tests, as `VYBELOG_MEMINFO` is for memory:
//! [`SYS_CPU_ENV`], [`CPU_IDLE_ENV`] and [`HWMON_ENV`].

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// The resource's name.
pub const CPU: &str = "cpu";

/// A directory shaped like `/sys/devices/system/cpu` (its `online` file and each
/// `cpuN/topology/thread_siblings_list`), for tests and the unusual machine.
pub const SYS_CPU_ENV: &str = "VYBELOG_SYS_CPU";

/// The measured idle CPUs, as a number, instead of a reading of `/proc/stat`. For tests.
pub const CPU_IDLE_ENV: &str = "VYBELOG_CPU_IDLE";

/// A directory shaped like `/sys/class/hwmon`, for tests.
pub const HWMON_ENV: &str = "VYBELOG_HWMON";

/// CPUs kept back where `resources.toml` says nothing: the user's rule on this machine is
/// "12 of 16, with 4 kept for the OS".
pub const DEFAULT_RESERVE: u32 = 4;

/// No new grant while the CPU package reads this many degrees or more, where
/// `resources.toml` says nothing.
pub const DEFAULT_MAX_TEMP_C: u32 = 100;

/// How long idle CPUs are measured over. One second: a shorter
/// window reads a compiler's pause between crates as an idle machine.
pub const IDLE_WINDOW: Duration = Duration::from_secs(1);

/// Parse a kernel CPU list (`0-3,8,10-11`), as `online`, `thread_siblings_list`, `taskset -c`
/// and systemd's `AllowedCPUs=` write it. `None` for anything else; empty text is no CPUs.
#[must_use]
pub fn parse_list(text: &str) -> Option<Vec<u32>> {
    let mut out = BTreeSet::new();
    for part in text.trim().split(',').map(str::trim) {
        if part.is_empty() {
            continue;
        }
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
                // A range of thousands is a typo, not a machine.
                if b < a || b - a > 4096 {
                    return None;
                }
                out.extend(a..=b);
            }
            None => {
                out.insert(part.parse().ok()?);
            }
        }
    }
    Some(out.into_iter().collect())
}

/// Write CPUs as a kernel CPU list, runs as ranges: `[2, 3, 4, 10]` is `2-4,10`.
#[must_use]
pub fn format_list(cpus: &[u32]) -> String {
    let set: BTreeSet<u32> = cpus.iter().copied().collect();
    let mut parts = Vec::new();
    let mut iter = set.into_iter().peekable();
    while let Some(first) = iter.next() {
        let mut last = first;
        while iter.peek() == Some(&(last + 1)) {
            last += 1;
            iter.next();
        }
        parts.push(if last == first {
            first.to_string()
        } else {
            format!("{first}-{last}")
        });
    }
    parts.join(",")
}

/// The online CPUs, grouped by physical core: each core's hyperthread siblings, lowest
/// first, and the cores in the order of their lowest CPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    cores: Vec<Vec<u32>>,
}

impl Topology {
    /// This machine's, from `/sys/devices/system/cpu` or the directory [`SYS_CPU_ENV`]
    /// names. Where that cannot be read, every CPU `available_parallelism` counts is a core
    /// of its own: the pool is still right, only the pairing is lost.
    #[must_use]
    pub fn read() -> Self {
        let dir = std::env::var_os(SYS_CPU_ENV)
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("/sys/devices/system/cpu"), PathBuf::from);
        Self::from_dir(&dir).unwrap_or_else(|| {
            let n = thread::available_parallelism().map_or(1, std::num::NonZero::get);
            Self::flat(u32::try_from(n).unwrap_or(u32::MAX))
        })
    }

    /// The topology a `/sys/devices/system/cpu`-shaped directory describes, or `None`
    /// where it has no readable `online` list.
    #[must_use]
    pub fn from_dir(dir: &Path) -> Option<Self> {
        let online = parse_list(&fs::read_to_string(dir.join("online")).ok()?)?;
        if online.is_empty() {
            return None;
        }
        let set: BTreeSet<u32> = online.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let mut cores = Vec::new();
        for &cpu in &online {
            if seen.contains(&cpu) {
                continue;
            }
            let path = dir.join(format!("cpu{cpu}/topology/thread_siblings_list"));
            let siblings = fs::read_to_string(path)
                .ok()
                .and_then(|t| parse_list(&t))
                .unwrap_or_default();
            let mut core: Vec<u32> = siblings
                .into_iter()
                .filter(|s| set.contains(s) && !seen.contains(s))
                .collect();
            if !core.contains(&cpu) {
                core.push(cpu);
                core.sort_unstable();
            }
            seen.extend(core.iter().copied());
            cores.push(core);
        }
        Some(Self::from_cores(cores))
    }

    /// `n` CPUs, each a core of its own.
    #[must_use]
    pub fn flat(n: u32) -> Self {
        Self::from_cores((0..n.max(1)).map(|c| vec![c]).collect())
    }

    /// The topology of these cores, each a list of sibling CPUs.
    #[must_use]
    pub fn from_cores(mut cores: Vec<Vec<u32>>) -> Self {
        for core in &mut cores {
            core.sort_unstable();
            core.dedup();
        }
        cores.retain(|c| !c.is_empty());
        cores.sort_by_key(|c| c[0]);
        Self { cores }
    }

    /// The cores, each its sibling CPUs.
    #[must_use]
    pub fn cores(&self) -> &[Vec<u32>] {
        &self.cores
    }

    /// Every online CPU, lowest first.
    #[must_use]
    pub fn online(&self) -> Vec<u32> {
        let mut all: Vec<u32> = self.cores.iter().flatten().copied().collect();
        all.sort_unstable();
        all
    }
}

/// What is kept back from the pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reserve {
    /// This many CPUs, taken as whole physical cores, lowest-numbered cores first.
    Count(u32),
    /// These CPUs, as `resources.toml` names them.
    Cpus(Vec<u32>),
}

/// The CPUs grants are made from, and those kept back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pool {
    /// Granted from, lowest first.
    pub cpus: Vec<u32>,
    /// Never granted, lowest first.
    pub reserved: Vec<u32>,
}

/// `count` CPUs of `among`, whole physical cores first and lowest-numbered cores first;
/// the last core is split only where `count` is odd.
fn whole_cores_first(topo: &Topology, among: &BTreeSet<u32>, count: usize) -> Vec<u32> {
    let mut out = Vec::new();
    for core in topo.cores() {
        let room = count.saturating_sub(out.len());
        if room == 0 {
            break;
        }
        out.extend(core.iter().filter(|c| among.contains(*c)).take(room));
    }
    out.sort_unstable();
    out
}

/// The pool: the online CPUs less the reserve, at most `capacity` of them.
///
/// The reserve is whole physical cores, lowest-numbered first (here CPUs 0, 8, 1 and 9),
/// not simply the lowest-numbered CPUs: kept back as 0 to 3, their siblings 8 to 11 would
/// be granted, and a job there would share its cores with everything the reserve is for.
/// A `capacity` below what is left keeps more back, the same way; one above it is cut to
/// it, since the reserve comes first. At least one CPU is always left.
///
/// # Errors
///
/// A named reserve that leaves no CPU.
pub fn pool(topo: &Topology, capacity: Option<u32>, reserve: &Reserve) -> Result<Pool, String> {
    let online: BTreeSet<u32> = topo.online().into_iter().collect();
    let n = online.len();
    if n == 0 {
        return Err("no CPU is online".to_owned());
    }
    let mut reserved: BTreeSet<u32> = match reserve {
        Reserve::Count(r) => {
            let r = usize::try_from(*r).unwrap_or(usize::MAX).min(n - 1);
            whole_cores_first(topo, &online, r).into_iter().collect()
        }
        Reserve::Cpus(list) => list
            .iter()
            .copied()
            .filter(|c| online.contains(c))
            .collect(),
    };
    if reserved.len() >= n {
        return Err(format!(
            "`reserved` keeps back every online CPU ({}); at least one must be left",
            format_list(&online.iter().copied().collect::<Vec<_>>())
        ));
    }
    let mut rest: BTreeSet<u32> = online.difference(&reserved).copied().collect();
    if let Some(cap) = capacity {
        let cap = usize::try_from(cap).unwrap_or(usize::MAX).max(1);
        if cap < rest.len() {
            let more = whole_cores_first(topo, &rest, rest.len() - cap);
            for c in more {
                rest.remove(&c);
                reserved.insert(c);
            }
        }
    }
    Ok(Pool {
        cpus: rest.into_iter().collect(),
        reserved: reserved.into_iter().collect(),
    })
}

/// `k` CPUs of `free`, topology-aware: whole free cores first (both siblings, so a job does
/// not share a core with another), then CPUs of cores already partly taken or reserved, and
/// only then a whole core split, leaving its sibling for the next grant. Lowest first
/// within each; fewer than `k` where `free` is smaller.
#[must_use]
pub fn choose(topo: &Topology, free: &BTreeSet<u32>, k: usize) -> Vec<u32> {
    let mut whole: Vec<&Vec<u32>> = Vec::new();
    let mut partial: Vec<u32> = Vec::new();
    for core in topo.cores() {
        if core.iter().all(|c| free.contains(c)) {
            whole.push(core);
        } else {
            partial.extend(core.iter().filter(|c| free.contains(*c)));
        }
    }
    let mut out: Vec<u32> = Vec::new();
    let mut split: Vec<u32> = Vec::new();
    for core in whole {
        if core.len() <= k - out.len() {
            out.extend(core);
        } else {
            split.extend(core);
        }
    }
    partial.sort_unstable();
    split.sort_unstable();
    for c in partial.into_iter().chain(split) {
        if out.len() >= k {
            break;
        }
        out.push(c);
    }
    out.sort_unstable();
    out
}

/// Idle and total time of the first (all-CPU) line of a `/proc/stat` text: idle is
/// `idle + iowait`, total the first eight fields (user to steal).
#[must_use]
pub fn parse_stat_totals(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let f: Vec<u64> = fields
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if f.len() < 5 {
        return None;
    }
    Some((f[3] + f[4], f.iter().sum()))
}

/// How many CPUs stood idle, measured over [`IDLE_WINDOW`] from `/proc/stat` (or the
/// number [`CPU_IDLE_ENV`] gives), of the `online` there are. `None` where it cannot be read.
#[must_use]
pub fn idle_cpus(online: usize) -> Option<f64> {
    if let Some(v) = std::env::var(CPU_IDLE_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        return Some(v);
    }
    let read = || {
        fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|t| parse_stat_totals(&t))
    };
    let (i0, t0) = read()?;
    thread::sleep(IDLE_WINDOW);
    let (i1, t1) = read()?;
    let total = t1.saturating_sub(t0).max(1);
    let share = i1.saturating_sub(i0) as f64 / total as f64;
    Some(online as f64 * share)
}

/// The CPU package's temperature in degrees: coretemp's `temp1` under `/sys/class/hwmon`
/// (or the directory [`HWMON_ENV`] names). `None` where there is none; a gate on an
/// unreadable sensor never holds a grant.
#[must_use]
pub fn package_temp_c() -> Option<f64> {
    let root = std::env::var_os(HWMON_ENV)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/sys/class/hwmon"), PathBuf::from);
    package_temp_in(&root)
}

/// [`package_temp_c`] under the hwmon directory `root`.
fn package_temp_in(root: &Path) -> Option<f64> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .filter(|d| fs::read_to_string(d.join("name")).is_ok_and(|n| n.trim() == "coretemp"))
        .find_map(|d| fs::read_to_string(d.join("temp1_input")).ok())
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map(|milli| milli / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This laptop: 8 cores, siblings `n` and `n + 8`.
    fn laptop() -> Topology {
        Topology::from_cores((0..8).map(|c| vec![c, c + 8]).collect())
    }

    fn set(cpus: &[u32]) -> BTreeSet<u32> {
        cpus.iter().copied().collect()
    }

    #[test]
    fn cpu_lists_parse_and_print_as_the_kernel_writes_them() {
        assert_eq!(
            parse_list("0-3,8,10-11\n"),
            Some(vec![0, 1, 2, 3, 8, 10, 11])
        );
        assert_eq!(parse_list(""), Some(vec![]));
        assert_eq!(parse_list("3,1,1"), Some(vec![1, 3]));
        assert_eq!(parse_list("4-2"), None);
        assert_eq!(parse_list("a"), None);
        assert_eq!(parse_list("0-99999"), None);
        assert_eq!(format_list(&[2, 3, 4, 10, 12, 13]), "2-4,10,12-13");
        assert_eq!(format_list(&[5]), "5");
        assert_eq!(format_list(&[]), "");
    }

    #[test]
    fn the_topology_is_read_from_sys() {
        let dir = tempfile::tempdir().expect("dir");
        fs::write(dir.path().join("online"), "0-3\n").expect("online");
        for (c, sib) in [(0, "0,2"), (1, "1,3"), (2, "0,2"), (3, "1,3")] {
            let t = dir.path().join(format!("cpu{c}/topology"));
            fs::create_dir_all(&t).expect("dir");
            fs::write(t.join("thread_siblings_list"), sib).expect("siblings");
        }
        let topo = Topology::from_dir(dir.path()).expect("topology");
        assert_eq!(topo.cores(), &[vec![0, 2], vec![1, 3]]);
        assert_eq!(topo.online(), vec![0, 1, 2, 3]);
        // A sibling list that cannot be read makes the CPU a core of its own.
        fs::remove_file(dir.path().join("cpu3/topology/thread_siblings_list")).expect("rm");
        fs::write(dir.path().join("cpu1/topology/thread_siblings_list"), "1").expect("w");
        let topo = Topology::from_dir(dir.path()).expect("topology");
        assert_eq!(topo.cores(), &[vec![0, 2], vec![1], vec![3]]);
        assert!(Topology::from_dir(&dir.path().join("none")).is_none());
        assert_eq!(Topology::flat(3).cores(), &[vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn the_reserve_is_whole_cores_lowest_first() {
        let p = pool(&laptop(), None, &Reserve::Count(4)).expect("pool");
        assert_eq!(p.reserved, vec![0, 1, 8, 9]);
        assert_eq!(format_list(&p.cpus), "2-7,10-15");
        // An odd reserve splits the last core only.
        let p = pool(&laptop(), None, &Reserve::Count(3)).expect("pool");
        assert_eq!(p.reserved, vec![0, 1, 8]);
        // Named CPUs are kept back as named, offline ones ignored.
        let p = pool(&laptop(), None, &Reserve::Cpus(vec![0, 1, 2, 3, 99])).expect("pool");
        assert_eq!(format_list(&p.cpus), "4-15");
        // At least one CPU is left.
        let p = pool(&laptop(), None, &Reserve::Count(40)).expect("pool");
        assert_eq!(p.cpus, vec![15]);
        assert!(pool(&laptop(), None, &Reserve::Cpus((0..16).collect())).is_err());
        // A capacity below what is left keeps more back, whole cores first; above it, the
        // reserve wins.
        let p = pool(&laptop(), Some(8), &Reserve::Count(4)).expect("pool");
        assert_eq!(format_list(&p.cpus), "4-7,12-15");
        assert_eq!(format_list(&p.reserved), "0-3,8-11");
        let p = pool(&laptop(), Some(14), &Reserve::Count(4)).expect("pool");
        assert_eq!(p.cpus.len(), 12);
        assert_eq!(
            pool(&Topology::flat(1), None, &Reserve::Count(4))
                .expect("pool")
                .cpus,
            vec![0]
        );
    }

    #[test]
    fn a_grant_takes_whole_cores_before_half_cores() {
        let topo = laptop();
        let pool: BTreeSet<u32> = (2..8).chain(10..16).collect();
        // Four CPUs: two whole cores.
        assert_eq!(choose(&topo, &pool, 4), vec![2, 3, 10, 11]);
        // Three: a whole core, then one CPU of the next.
        assert_eq!(choose(&topo, &pool, 3), vec![2, 3, 10]);
        // With core 2 half taken (CPU 2 granted to someone), one CPU goes on its sibling,
        // and the whole cores stay whole.
        let free: BTreeSet<u32> = pool.iter().copied().filter(|c| *c != 2).collect();
        assert_eq!(choose(&topo, &free, 1), vec![10]);
        assert_eq!(choose(&topo, &free, 3), vec![3, 10, 11]);
        // A reserve of 0-3 leaves 8-11 as half cores: whole cores 4-7 come first.
        let free: BTreeSet<u32> = (4..16).collect();
        assert_eq!(choose(&topo, &free, 2), vec![4, 12]);
        assert_eq!(choose(&topo, &free, 9), vec![4, 5, 6, 7, 8, 12, 13, 14, 15]);
        // Asked for more than is free: what there is.
        assert_eq!(choose(&topo, &set(&[5, 13]), 4), vec![5, 13]);
        assert!(choose(&topo, &set(&[]), 2).is_empty());
    }

    #[test]
    fn idle_time_is_read_from_proc_stat() {
        let text = "cpu  100 5 50 800 20 1 2 3 0 0\ncpu0 1 2 3 4 5 6 7 8 9 10\n";
        assert_eq!(parse_stat_totals(text), Some((820, 981)));
        assert_eq!(parse_stat_totals("intr 1 2\n"), None);
        assert_eq!(parse_stat_totals("cpu 1 2\n"), None);
        let real = fs::read_to_string("/proc/stat").expect("/proc/stat");
        assert!(parse_stat_totals(&real).is_some());
    }

    #[test]
    fn the_package_temperature_is_coretemps_temp1() {
        let dir = tempfile::tempdir().expect("dir");
        let other = dir.path().join("hwmon0");
        let core = dir.path().join("hwmon3");
        for (d, name, milli) in [(&other, "nvme", "40000"), (&core, "coretemp", "91500")] {
            fs::create_dir_all(d).expect("dir");
            fs::write(d.join("name"), format!("{name}\n")).expect("name");
            fs::write(d.join("temp1_input"), format!("{milli}\n")).expect("temp");
        }
        assert_eq!(package_temp_in(dir.path()), Some(91.5));
        assert_eq!(package_temp_in(&dir.path().join("none")), None);
        fs::write(core.join("name"), "acpitz\n").expect("name");
        assert_eq!(package_temp_in(dir.path()), None);
    }
}

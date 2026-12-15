-- GENERATED FILE - do not edit.
-- Emitted by `cargo test -p vybelog-graph --test schema_snapshot`
-- from crates/vybelog-graph/src/schema.rs, which derives the endpoint
-- constraints from vybelog_core::RULES.

CREATE TABLE IF NOT EXISTS `node` (
  id     VARCHAR(24) NOT NULL PRIMARY KEY,
  ntype  VARCHAR(16) NOT NULL,
  UNIQUE KEY uk_node_id_type (id, ntype),
  KEY ix_node_ntype (ntype),
  CONSTRAINT ck_node_ntype CHECK (ntype IN ('Decision', 'Claim', 'Question', 'Experiment', 'Measurement', 'Artifact', 'Agent', 'Run', 'Config'))
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `config` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Config. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Config',
  name    VARCHAR(255) NOT NULL,
  CONSTRAINT ck_config_ntype CHECK (ntype = 'Config'),
  CONSTRAINT fk_config_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `config_kv` (
  config_id VARCHAR(24) NOT NULL,
  `k`       VARCHAR(191) NOT NULL,
  `v`       TEXT NOT NULL,
  PRIMARY KEY (config_id, `k`),
  CONSTRAINT fk_config_kv_config FOREIGN KEY (config_id) REFERENCES `config` (id)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `claim` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Claim. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Claim',
  `text`    TEXT NOT NULL,
  kind      VARCHAR(8) NOT NULL,
  -- Declared status: frozen at write time. Lifecycle truth is computed by the
  -- `claim_effective` view from the edges, because an append-only row can never
  -- be corrected and a stale `superseded` flag is exactly the defect of
  -- document-centric stores.
  status    VARCHAR(12) NOT NULL,
  -- `under-config` is MANDATORY. NOT NULL plus a foreign key is what
  -- makes that a schema-level rejection rather than a lint.
  config_id VARCHAR(24) NOT NULL,
  n         BIGINT NULL,
  metric    VARCHAR(191) NULL,
  `value`   DOUBLE NULL,
  sigma     DOUBLE NULL,
  -- Unbounded: agents write how a claim was established as a sentence, and at
  -- VARCHAR(191) one write in twelve was refused for it.
  method    TEXT NULL,
  -- Target for `caveated-by`'s composite foreign key.
  UNIQUE KEY uk_claim_id_kind (id, kind),
  KEY ix_claim_config (config_id),
  KEY ix_claim_n (n),
  CONSTRAINT ck_claim_ntype CHECK (ntype = 'Claim'),
  CONSTRAINT fk_claim_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT fk_claim_config FOREIGN KEY (config_id) REFERENCES `config` (id),
  CONSTRAINT ck_claim_kind CHECK (kind IN ('finding', 'caveat')),
  CONSTRAINT ck_claim_status CHECK (status IN ('active', 'superseded', 'retracted')),
  CONSTRAINT ck_claim_n CHECK (n IS NULL OR n >= 0),
  CONSTRAINT ck_claim_sigma CHECK (sigma IS NULL OR sigma >= 0)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `decision` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Decision. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Decision',
  `text`    TEXT NOT NULL,
  rationale TEXT NOT NULL,
  status    VARCHAR(12) NOT NULL,
  CONSTRAINT ck_decision_ntype CHECK (ntype = 'Decision'),
  CONSTRAINT fk_decision_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_decision_status CHECK (status IN ('proposed', 'accepted', 'rejected'))
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `question` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Question. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Question',
  `text` TEXT NOT NULL,
  CONSTRAINT ck_question_ntype CHECK (ntype = 'Question'),
  CONSTRAINT fk_question_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `experiment` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Experiment. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Experiment',
  name      VARCHAR(191) NOT NULL,
  protocol  TEXT NOT NULL,
  status    VARCHAR(12) NOT NULL,
  -- Mandatory for the same reason as on `claim`.
  config_id VARCHAR(24) NOT NULL,
  KEY ix_experiment_config (config_id),
  CONSTRAINT ck_experiment_ntype CHECK (ntype = 'Experiment'),
  CONSTRAINT fk_experiment_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT fk_experiment_config FOREIGN KEY (config_id) REFERENCES `config` (id),
  CONSTRAINT ck_experiment_status CHECK (status IN ('planned', 'running', 'done', 'abandoned'))
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `measurement` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Measurement. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Measurement',
  metric  VARCHAR(191) NOT NULL,
  `value` DOUBLE NOT NULL,
  units   VARCHAR(64) NOT NULL,
  n       BIGINT NULL,
  sigma   DOUBLE NULL,
  CONSTRAINT ck_measurement_ntype CHECK (ntype = 'Measurement'),
  CONSTRAINT fk_measurement_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_measurement_n CHECK (n IS NULL OR n >= 0),
  CONSTRAINT ck_measurement_sigma CHECK (sigma IS NULL OR sigma >= 0)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `artifact` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Artifact. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Artifact',
  kind        VARCHAR(32) NOT NULL,
  path_or_sha TEXT NOT NULL,
  CONSTRAINT ck_artifact_ntype CHECK (ntype = 'Artifact'),
  CONSTRAINT fk_artifact_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `agent` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Agent. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Agent',
  name         VARCHAR(191) NOT NULL,
  capabilities TEXT NOT NULL,
  CONSTRAINT ck_agent_ntype CHECK (ntype = 'Agent'),
  CONSTRAINT fk_agent_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype)
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `run` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  -- Pinned to a literal so the composite foreign key below can prove the spine
  -- row really is a Run. Without it `id` alone would let a Claim row hang
  -- off an Agent spine row.
  ntype   VARCHAR(16) NOT NULL DEFAULT 'Run',
  started VARCHAR(40) NOT NULL,
  ended   VARCHAR(40) NULL,
  image   VARCHAR(255) NOT NULL,
  host    VARCHAR(191) NOT NULL,
  project VARCHAR(64) NULL,
  track   VARCHAR(96) NULL,
  mark    VARCHAR(12) NULL,
  KEY ix_run_project (project),
  KEY ix_run_track (track),
  CONSTRAINT ck_run_ntype CHECK (ntype = 'Run'),
  CONSTRAINT fk_run_node FOREIGN KEY (id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_run_mark CHECK (mark IS NULL OR mark IN ('brief', 'handoff', 'close', 'directive', 'push', 'outcome'))
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `edge` (
  id             VARCHAR(24) NOT NULL PRIMARY KEY,
  etype          VARCHAR(16) NOT NULL,
  src_id         VARCHAR(24) NOT NULL,
  src_type       VARCHAR(16) NOT NULL,
  dst_id         VARCHAR(24) NOT NULL,
  dst_type       VARCHAR(16) NOT NULL,
  -- Non-NULL only for `caveated-by`; NULL skips the foreign key below.
  dst_claim_kind VARCHAR(8) NULL,
  reason         TEXT NULL,
  -- Target of `edge_void`'s foreign key, which makes a voiding's copy of the
  -- type it voided truthful.
  UNIQUE KEY uk_edge_id_type (id, etype),
  KEY ix_edge_dst (etype, dst_id),
  KEY ix_edge_src (etype, src_id),
  -- These two make an endpoint's declared type unforgeable.
  CONSTRAINT fk_edge_src FOREIGN KEY (src_id, src_type) REFERENCES `node` (id, ntype),
  CONSTRAINT fk_edge_dst FOREIGN KEY (dst_id, dst_type) REFERENCES `node` (id, ntype),
  -- Forces `caveated-by` to land on a Claim whose kind really is `caveat`.
  CONSTRAINT fk_edge_dst_kind FOREIGN KEY (dst_id, dst_claim_kind) REFERENCES `claim` (id, kind),
  CONSTRAINT ck_edge_etype CHECK (etype IN ('supersedes', 'retracts', 'contradicts', 'caveated-by', 'measured-by', 'derived-from', 'yields', 'answers', 'supports', 'tests', 'takes', 'waits-on', 'produced-by', 'ran-as')),
  -- Nothing supersedes, contradicts or caveats itself.
  CONSTRAINT ck_edge_no_self_loop CHECK (src_id <> dst_id),
  CONSTRAINT ck_edge_endpoints CHECK (
    (etype = 'supersedes' AND src_type IN ('Claim', 'Decision') AND dst_type IN ('Claim', 'Decision') AND dst_claim_kind IS NULL)
    OR
    (etype = 'retracts' AND src_type IN ('Claim', 'Decision') AND dst_type IN ('Claim', 'Decision') AND dst_claim_kind IS NULL)
    OR
    (etype = 'contradicts' AND src_type IN ('Claim') AND dst_type IN ('Claim') AND dst_claim_kind IS NULL)
    OR
    (etype = 'caveated-by' AND src_type IN ('Claim') AND dst_type IN ('Claim') AND dst_claim_kind = 'caveat')
    OR
    (etype = 'measured-by' AND src_type IN ('Claim') AND dst_type IN ('Measurement') AND dst_claim_kind IS NULL)
    OR
    (etype = 'derived-from' AND src_type IN ('Claim') AND dst_type IN ('Artifact', 'Measurement', 'Claim', 'Decision', 'Question') AND dst_claim_kind IS NULL)
    OR
    (etype = 'yields' AND src_type IN ('Experiment') AND dst_type IN ('Measurement') AND dst_claim_kind IS NULL)
    OR
    (etype = 'answers' AND src_type IN ('Claim', 'Decision') AND dst_type IN ('Question') AND dst_claim_kind IS NULL)
    OR
    (etype = 'supports' AND src_type IN ('Claim') AND dst_type IN ('Decision') AND dst_claim_kind IS NULL)
    OR
    (etype = 'tests' AND src_type IN ('Experiment') AND dst_type IN ('Claim', 'Question') AND dst_claim_kind IS NULL)
    OR
    (etype = 'takes' AND src_type IN ('Decision') AND dst_type IN ('Claim') AND dst_claim_kind IS NULL)
    OR
    (etype = 'waits-on' AND src_type IN ('Claim') AND dst_type IN ('Claim', 'Question') AND dst_claim_kind IS NULL)
    OR
    (etype = 'produced-by' AND src_type IN ('Decision', 'Claim', 'Question', 'Experiment', 'Measurement', 'Artifact', 'Agent', 'Run', 'Config') AND dst_type IN ('Run') AND dst_claim_kind IS NULL)
    OR
    (etype = 'ran-as' AND src_type IN ('Run') AND dst_type IN ('Agent') AND dst_claim_kind IS NULL)
  ),
  CONSTRAINT ck_edge_reason CHECK (etype NOT IN ('supersedes', 'retracts', 'contradicts') OR (reason IS NOT NULL AND TRIM(reason) <> ''))
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `edge_void` (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,
  edge_id VARCHAR(24) NOT NULL,
  -- The voided edge's type, for the CHECK below; the foreign key makes it true.
  etype   VARCHAR(16) NOT NULL,
  reason  TEXT NOT NULL,
  -- Who voided it and when: a Run, ran-as an Agent.
  run_id  VARCHAR(24) NOT NULL,
  KEY ix_edge_void_edge (edge_id, etype),
  CONSTRAINT fk_edge_void_edge FOREIGN KEY (edge_id, etype) REFERENCES `edge` (id, etype),
  CONSTRAINT fk_edge_void_run FOREIGN KEY (run_id) REFERENCES `run` (id),
  CONSTRAINT ck_edge_void_etype CHECK (etype IN ('supersedes', 'retracts', 'contradicts', 'caveated-by', 'measured-by', 'derived-from', 'yields', 'answers', 'supports', 'tests', 'takes', 'waits-on')),
  CONSTRAINT ck_edge_void_reason CHECK (TRIM(reason) <> '')
) ENGINE=InnoDB;

CREATE TABLE IF NOT EXISTS `register_id` (
  project VARCHAR(64) NOT NULL,
  prefix  VARCHAR(4) NOT NULL,
  n       INT UNSIGNED NOT NULL,
  node_id VARCHAR(24) NOT NULL,
  ntype   VARCHAR(16) NOT NULL,
  PRIMARY KEY (project, prefix, n),
  -- One node has one id in a register of a project.
  UNIQUE KEY uk_register_id_node (node_id, project, prefix),
  -- The node's declared type is truthful, as on every attribute table.
  CONSTRAINT fk_register_id_node FOREIGN KEY (node_id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_register_id_n CHECK (n > 0),
  CONSTRAINT ck_register_id_prefix CHECK ((prefix = 'OW' AND ntype = 'Claim'))
) ENGINE=InnoDB;

CREATE OR REPLACE VIEW `graph_edge` AS
  SELECT id, etype, src_id, src_type, dst_id, dst_type, reason FROM `edge`
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Claim', config_id, 'Config', NULL FROM `claim`
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Experiment', config_id, 'Config', NULL FROM `experiment`;

CREATE OR REPLACE VIEW `claim_effective` AS
  SELECT c.id, c.`text`, c.kind, c.status AS declared_status,
         CASE
           WHEN r.dst_id IS NOT NULL THEN 'retracted'
           WHEN s.dst_id IS NOT NULL THEN 'superseded'
           ELSE 'active'
         END AS effective_status,
         c.config_id, c.n, c.metric, c.`value`, c.sigma, c.method
  FROM `claim` c
  LEFT JOIN (SELECT e.dst_id FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id WHERE e.etype IN ('retracts') AND e_v.edge_id IS NULL GROUP BY e.dst_id) r ON r.dst_id = c.id
  LEFT JOIN (SELECT e.dst_id FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id WHERE e.etype IN ('supersedes') AND e_v.edge_id IS NULL GROUP BY e.dst_id) s ON s.dst_id = c.id;

CREATE OR REPLACE VIEW `decision_effective` AS
  SELECT d.id, d.`text`, d.rationale, d.status AS declared_status,
         CASE
           WHEN r.dst_id IS NOT NULL THEN 'retracted'
           WHEN s.dst_id IS NOT NULL THEN 'superseded'
           ELSE 'active'
         END AS effective_status
  FROM `decision` d
  LEFT JOIN (SELECT e.dst_id FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id WHERE e.etype IN ('retracts') AND e_v.edge_id IS NULL GROUP BY e.dst_id) r ON r.dst_id = d.id
  LEFT JOIN (SELECT e.dst_id FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id WHERE e.etype IN ('supersedes') AND e_v.edge_id IS NULL GROUP BY e.dst_id) s ON s.dst_id = d.id;

CREATE OR REPLACE VIEW `question_effective` AS
  SELECT q.id, q.`text`,
         CASE WHEN a.dst_id IS NOT NULL THEN 'answered' ELSE 'open' END AS effective_status
  FROM `question` q
  LEFT JOIN (SELECT e.dst_id
               FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id
               LEFT JOIN (SELECT e.dst_id FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id WHERE e.etype IN ('retracts', 'supersedes') AND e_v.edge_id IS NULL GROUP BY e.dst_id) g ON g.dst_id = e.src_id
              WHERE e.etype = 'answers' AND e_v.edge_id IS NULL AND g.dst_id IS NULL
              GROUP BY e.dst_id) a ON a.dst_id = q.id;

CREATE OR REPLACE VIEW `node_label` AS
    SELECT id, 'Claim'       AS ntype, `text`                                        AS label FROM `claim`
    UNION ALL SELECT id, 'Decision',    `text`                                                FROM `decision`
    UNION ALL SELECT id, 'Question',    `text`                                                FROM `question`
    UNION ALL SELECT id, 'Experiment',  name                                                  FROM `experiment`
    UNION ALL SELECT id, 'Measurement', CONCAT(metric, ' = ', `value`, ' ', units)            FROM `measurement`
    UNION ALL SELECT id, 'Artifact',    CONCAT(kind, ': ', path_or_sha)                       FROM `artifact`
    UNION ALL SELECT id, 'Agent',       name                                                  FROM `agent`
    UNION ALL SELECT id, 'Run',         CONCAT(image, ' on ', host, ' started ', started)     FROM `run`
    UNION ALL SELECT id, 'Config',      name                                                  FROM `config`;

CREATE OR REPLACE VIEW `node_written` AS
  SELECT pb.src_id AS id, MAX(r.started) AS written
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by'
   GROUP BY pb.src_id;

CREATE OR REPLACE VIEW `node_project` AS
  SELECT DISTINCT pb.src_id AS id, r.project
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by' AND r.project IS NOT NULL;

CREATE OR REPLACE VIEW `node_track` AS
  SELECT pb.src_id AS id, r.track, r.mark, r.project, r.started AS written
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by' AND r.track IS NOT NULL;

CREATE OR REPLACE VIEW `open_contradiction` AS
  SELECT e.id AS edge_id, e.reason,
         a.id AS claim_a, a.`text` AS text_a, a.config_id AS config_a, a.n AS n_a,
         b.id AS claim_b, b.`text` AS text_b, b.config_id AS config_b, b.n AS n_b
  FROM (SELECT e.id, e.src_id, e.dst_id, e.reason FROM `edge` e LEFT JOIN `edge_void` e_v ON e_v.edge_id = e.id
         WHERE e.etype = 'contradicts' AND e_v.edge_id IS NULL) e
  JOIN `claim_effective` a ON a.id = e.src_id
  JOIN `claim_effective` b ON b.id = e.dst_id
  WHERE a.effective_status = 'active'
    AND b.effective_status = 'active';


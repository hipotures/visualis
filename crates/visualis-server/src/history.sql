-- Give arrival order a stable key even after VACUUM. Rebuild existing v0
-- databases once inside the same transaction as the derived indexes.
ALTER TABLE measurements RENAME TO old_measurements;
CREATE TABLE measurements (
    seq INTEGER PRIMARY KEY,
    experiment_id TEXT NOT NULL, id TEXT NOT NULL, version INTEGER NOT NULL,
    observed_ms INTEGER NOT NULL, payload TEXT NOT NULL, source_id TEXT NOT NULL,
    UNIQUE(experiment_id,id)
);
CREATE TABLE history (
    experiment_id TEXT PRIMARY KEY, samples INTEGER NOT NULL,
    latest INTEGER NOT NULL, cursor INTEGER NOT NULL
);
CREATE TABLE snapshots (
    experiment_id TEXT NOT NULL, dataset TEXT NOT NULL,
    observed_ms INTEGER NOT NULL, id TEXT NOT NULL,
    PRIMARY KEY(experiment_id,dataset,observed_ms,id)
) WITHOUT ROWID;
CREATE TRIGGER index_sample AFTER INSERT ON measurements BEGIN
    INSERT INTO history VALUES(NEW.experiment_id,1,NEW.observed_ms,NEW.seq)
    ON CONFLICT(experiment_id) DO UPDATE SET samples=samples+1,
        latest=max(latest,excluded.latest),cursor=excluded.cursor;
    INSERT INTO snapshots
    SELECT NEW.experiment_id,j.key,NEW.observed_ms,NEW.id
    FROM definitions d,json_each(d.payload,'$.datasets') ds,json_each(NEW.payload,'$.datasets') j
    WHERE d.experiment_id=NEW.experiment_id AND d.version=NEW.version
      AND ds.value->>'mode'='snapshot' AND j.key=ds.value->>'id';
END;
INSERT INTO measurements(experiment_id,id,version,observed_ms,payload,source_id)
SELECT experiment_id,id,version,observed_ms,payload,source_id FROM old_measurements ORDER BY rowid;
DROP TABLE old_measurements;
CREATE INDEX measurements_time ON measurements(experiment_id,observed_ms,id);
CREATE INDEX measurements_arrival ON measurements(experiment_id,seq);
PRAGMA user_version=1;

-- A result may be adopted once. A retry resolves to the original revision
-- even after the document has been changed, restored or unshared.
CREATE TABLE run_results (
    run TEXT PRIMARY KEY REFERENCES runs(id),
    document TEXT NOT NULL,
    version INTEGER NOT NULL,
    FOREIGN KEY(document,version) REFERENCES revisions(document,version)
);
CREATE INDEX results_by_file ON run_results(document,version);

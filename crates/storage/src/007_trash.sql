-- Keep the identity and every version together when a project file is removed.
ALTER TABLE documents ADD COLUMN removed INTEGER;
CREATE INDEX removed_by_space ON documents(space, removed) WHERE removed IS NOT NULL;

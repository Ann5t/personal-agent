-- A service has an immutable receiving origin. Removing it, rotating a
-- credential or removing a conversation invalidates the saved approval.
CREATE TABLE service_access (
 space TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
 service TEXT NOT NULL REFERENCES services(id) ON DELETE CASCADE,
 created INTEGER NOT NULL,
 PRIMARY KEY (space,service)
) WITHOUT ROWID;
CREATE INDEX service_access_target ON service_access(service);

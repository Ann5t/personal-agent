-- Disposable copies, deliberately excluded from portable backups and project search.
CREATE TABLE inbox_pdf (
   id TEXT PRIMARY KEY,
   notice TEXT NOT NULL REFERENCES notices(id) ON DELETE CASCADE,
   name TEXT NOT NULL,
   url TEXT NOT NULL,
   digest TEXT NOT NULL,
   body BLOB NOT NULL CHECK(length(body) BETWEEN 16 AND 8388608),
   UNIQUE(notice,url),
   UNIQUE(notice,digest)
);

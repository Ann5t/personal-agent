-- Structured receipts keep actual source links separate from generated text.
ALTER TABLE notices ADD COLUMN brief TEXT NOT NULL DEFAULT 'null' CHECK(json_valid(brief));

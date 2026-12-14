-- A preview can stop mid-codepoint or consist only of an ASCII header.
-- Cache the encoding measured while hashing all parts of a sealed file.
ALTER TABLE payloads ADD COLUMN encoding TEXT;

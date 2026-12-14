-- One-time conversion of single-file drafts, including unsent drafts owned by paired devices.
UPDATE prefs SET value = json_remove(json_set(value, '$.references',
    CASE WHEN json_type(value,'$.reference') = 'object' THEN json_array(json_extract(value,'$.reference')) ELSE json('[]') END
), '$.reference')
WHERE key LIKE 'draft:%' AND json_valid(value) AND json_type(value,'$.reference') IS NOT NULL;

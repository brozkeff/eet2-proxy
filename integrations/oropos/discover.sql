-- Read-only schema discovery; run with psql against the ORO POS database.
-- Queries inspect catalog metadata only.
BEGIN READ ONLY;
SET LOCAL search_path = pg_catalog;

SELECT n.nspname AS schema_name, c.relname AS relation_name, c.relkind AS relation_kind
FROM pg_catalog.pg_class AS c
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
  AND lower(c.relname) IN ('ticket', 'transactions', 'pos_transaction', 'ticket_properties')
ORDER BY 1, 2;

SELECT n.nspname AS schema_name, c.relname AS relation_name,
       a.attnum AS ordinal, a.attname AS column_name,
       pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type,
       a.attnotnull AS not_null,
       pg_catalog.pg_get_expr(d.adbin, d.adrelid) AS default_expression
FROM pg_catalog.pg_class AS c
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
JOIN pg_catalog.pg_attribute AS a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
LEFT JOIN pg_catalog.pg_attrdef AS d ON d.adrelid = c.oid AND d.adnum = a.attnum
WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
  AND lower(c.relname) IN ('ticket', 'transactions', 'pos_transaction', 'ticket_properties')
ORDER BY 1, 2, 3;

SELECT n.nspname AS schema_name, c.relname AS relation_name,
       con.conname AS constraint_name, con.contype AS constraint_type,
       pg_catalog.pg_get_constraintdef(con.oid, true) AS definition
FROM pg_catalog.pg_constraint AS con
JOIN pg_catalog.pg_class AS c ON c.oid = con.conrelid
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
WHERE n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
  AND lower(c.relname) IN ('ticket', 'transactions', 'pos_transaction', 'ticket_properties')
ORDER BY 1, 2, 3;

SELECT schemaname AS schema_name, tablename AS relation_name,
       indexname AS index_name, indexdef AS definition
FROM pg_catalog.pg_indexes
WHERE schemaname NOT IN ('pg_catalog', 'information_schema') AND schemaname NOT LIKE 'pg_toast%'
  AND lower(tablename) IN ('ticket', 'transactions', 'pos_transaction', 'ticket_properties')
ORDER BY 1, 2, 3;

SELECT n.nspname AS schema_name, c.relname AS relation_name,
       t.tgname AS trigger_name, t.tgenabled AS enabled,
       pg_catalog.pg_get_triggerdef(t.oid, true) AS definition
FROM pg_catalog.pg_trigger AS t
JOIN pg_catalog.pg_class AS c ON c.oid = t.tgrelid
JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace
WHERE NOT t.tgisinternal
  AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
  AND lower(c.relname) IN ('ticket', 'transactions', 'pos_transaction', 'ticket_properties')
ORDER BY 1, 2, 3;

COMMIT;

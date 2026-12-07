-- CREATE EXTENSION pgcrypto;
/* DROP EXTENSION pgcrypto; */
/* nested /* ALTER EXTENSION x */ still a comment: CREATE EXTENSION y */
SELECT 'CREATE EXTENSION pgcrypto';
SELECT 'it''s CREATE EXTENSION in a string';
SELECT E'escaped \' CREATE EXTENSION still in the string';
SELECT "CREATE EXTENSION" FROM t;
COMMENT ON TABLE t IS 'drop extension citext';
CREATE TABLE create_extension_log (extension text);
SELECT create_extension, drop_extension FROM t;
CREATE INDEX extension_idx ON t (extension);
DO $$ BEGIN RAISE NOTICE 'CREATE EXTENSION is refused'; END $$;
SELECT $1, $2 FROM t;
DO $$ BEGIN PERFORM 1; END $$;
CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$;
SELECT CASE WHEN true THEN 1 ELSE 0 END;
PREPARE probe AS SELECT 1;
SELECT 'C:\path', E'\\';
CREATE TABLE commits (begin_at timestamptz, "end" int);
SELECT $é$ it's text $é$;
SELECT café$x FROM t;
SELECT 1 AS load;

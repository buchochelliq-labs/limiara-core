CREATE EXTENSION pgcrypto;
alter extension pgcrypto update;
DROP EXTENSION IF EXISTS pgcrypto;
Create   Extension	hstore;
CrEaTe
  extension citext;
DROP /* a comment between */ EXTENSION citext;
ALTER -- a comment to the end of the line
EXTENSION hstore UPDATE;
SELECT 'it''s quoted'; CREATE EXTENSION after_a_quote;
SELECT E'\''; CREATE EXTENSION after_an_escaped_quote; -- '
SELECT '\'; CREATE EXTENSION without_standard_strings; -- '
DO $$ BEGIN CREATE EXTENSION in_a_do_block; END $$;
CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $body$
BEGIN
  DROP EXTENSION in_a_function;
END
$body$;
/* nested /* comments */ end here */ CREATE EXTENSION after_nested_comments;
COMMIT;
begin;
END;
rollback;
SAVEPOINT s; RELEASE s;
START TRANSACTION;
ABORT;
PREPARE TRANSACTION 'x';
\! id
SELECT 1; \set ON_ERROR_STOP off
SELECT $é$ ' $é$;
COMMIT;
SELECT 1$$ ' $$;
CREATE EXTENSION after_a_number;
LOAD 'plugins/x';
-- '

# Refuses the statements a plugin migration may not hold.
#
#   awk -f check-plugin-migration.awk FILE...
#
# Prints one `FILE:LINE: ...` line for each refused statement and exits 1
# when it finds one. A plugin migration may not:
#
# - create, alter or drop an extension. Only the bootstrap role may install
#   database code (#337);
# - end, roll back or restart the transaction the runner applies it in
#   (BEGIN, START, COMMIT, END, ROLLBACK, ABORT, SAVEPOINT, RELEASE,
#   PREPARE TRANSACTION), which would commit part of it without its ledger
#   row;
# - LOAD a shared library;
# - hold a psql meta-command (a backslash outside a string).
#
# This check is the early, readable answer, not the boundary. The database
# itself refuses extension changes from every role but the bootstrap
# superuser (the event trigger in init/010_roles.sql.tmpl), and the runner
# sends a plugin migration to the server as one command string, which psql
# does not read for meta-commands (run-migrations.sh). A tokenizer can be
# fooled by SQL it reads differently from PostgreSQL, and those two cannot.
#
# The words are matched as SQL tokens: in any letter case, across spaces,
# newlines and comments, and not inside a comment, a quoted string or a
# quoted identifier. The bodies of dollar-quoted strings are read as SQL,
# since in a migration they are functions and DO blocks, so an extension
# statement in one is refused (their BEGIN and END are PL/pgSQL blocks, not
# transactions). Every file is read twice, once with standard strings and
# once with backslash escapes in all strings (as `standard_conforming_strings
# = off` would read them), and a statement either reading finds is refused.
# Plain POSIX awk, read byte by byte (LC_ALL=C): it runs in the migration
# image's BusyBox.

function emit(token, line, first) {
  tokens++
  token_text[tokens] = token
  token_line[tokens] = line
  token_first[tokens] = first
}

# Appends the tokens of `sql`, whose first line is `line`, and returns the
# number of lines it spans. `backslashes` reads every string with backslash
# escapes; an E'' string always has them. `top` is 1 for the file itself
# and 0 for a dollar-quoted body; only the file's own statements can be
# transaction control or psql meta-commands.
function lex(sql, line, backslashes, top,    size, i, c, pair, word, word_line, at_start, state, depth, escaped, rest, opening, tag_length, close_at, body) {
  size = length(sql)
  i = 1
  word = ""
  at_start = top
  state = "code"
  while (i <= size) {
    c = substr(sql, i, 1)
    if (state == "code") {
      # Identifiers may hold any byte above ASCII and, after their first
      # character, a dollar sign; a number ends at one, as `1$$` is a
      # number and a dollar quote.
      if (c ~ /[A-Za-z0-9_\200-\377]/ || (c == "$" && word != "" && word !~ /^[0-9]/)) {
        if (word == "") word_line = line
        word = word c
        i++
        continue
      }
      if (word != "") { emit(word, word_line, at_start); at_start = 0 }
      if (c == "'") {
        escaped = backslashes || word == "E" || word == "e"
        word = ""
        state = "string"
        i++
        continue
      }
      word = ""
      pair = substr(sql, i, 2)
      if (pair == "--") { state = "line comment"; i += 2; continue }
      if (pair == "/*") { state = "block comment"; depth = 1; i += 2; continue }
      if (c == "\"") { state = "identifier"; i++; continue }
      if (c == "$") {
        rest = substr(sql, i)
        if (match(rest, /^\$([A-Za-z_\200-\377][A-Za-z0-9_\200-\377]*)?\$/)) {
          tag_length = RLENGTH
          opening = substr(rest, 1, tag_length)
          close_at = index(substr(rest, tag_length + 1), opening)
          if (close_at == 0) body = substr(rest, tag_length + 1)
          else body = substr(rest, tag_length + 1, close_at - 1)
          emit(";", line, 0)
          line += lex(body, line, backslashes, 0)
          emit(";", line, 0)
          at_start = 0
          if (close_at == 0) i = size + 1
          else i += tag_length + close_at - 1 + tag_length
          continue
        }
      }
      if (c == "\n") line++
      else if (c == ";") { emit(";", line, 0); at_start = top }
      else if (c == "\\") { if (top) emit("\\", line, 0); at_start = 0 }
      else if (c !~ /[ \t\r\f\v]/) { emit(";", line, 0); at_start = 0 }
      i++
      continue
    }
    if (state == "line comment") {
      if (c == "\n") { line++; state = "code" }
      i++
      continue
    }
    if (state == "block comment") {
      pair = substr(sql, i, 2)
      if (pair == "/*") { depth++; i += 2; continue }
      if (pair == "*/") {
        depth--
        i += 2
        if (depth == 0) state = "code"
        continue
      }
      if (c == "\n") line++
      i++
      continue
    }
    if (state == "string") {
      if (escaped && c == "\\") {
        if (substr(sql, i + 1, 1) == "\n") line++
        i += 2
        continue
      }
      if (c == "'") {
        if (substr(sql, i + 1, 1) == "'") { i += 2; continue }
        state = "code"
        emit(";", line, 0)
        at_start = 0
        i++
        continue
      }
      if (c == "\n") line++
      i++
      continue
    }
    # A quoted identifier, where "" is a quote.
    if (c == "\"") {
      if (substr(sql, i + 1, 1) == "\"") { i += 2; continue }
      state = "code"
      emit(";", line, 0)
      at_start = 0
      i++
      continue
    }
    if (c == "\n") line++
    i++
  }
  if (word != "") emit(word, word_line, at_start)
  return count_newlines(sql)
}

function count_newlines(text,    copy) {
  copy = text
  return gsub(/\n/, "", copy)
}

function refuse(file, line, message,    key) {
  key = file SUBSEP line SUBSEP message
  if (key in reported) return
  reported[key] = 1
  printf "%s:%d: %s\n", file, line, message
  refused = 1
}

function check(file, sql,    reading, i, word, next_word) {
  for (reading = 0; reading <= 1; reading++) {
    tokens = 0
    lex(sql, 1, reading, 1)
    for (i = 1; i <= tokens; i++) {
      word = toupper(token_text[i])
      next_word = i < tokens ? toupper(token_text[i + 1]) : ""
      if ((word == "CREATE" || word == "ALTER" || word == "DROP") && next_word == "EXTENSION")
        refuse(file, token_line[i], word " EXTENSION is not allowed in a plugin migration")
      else if (word == "\\")
        refuse(file, token_line[i], "a psql meta-command is not allowed in a plugin migration")
      else if (token_first[i] && (word == "BEGIN" || word == "START" || word == "COMMIT" || word == "END" || word == "ROLLBACK" || word == "ABORT" || word == "SAVEPOINT" || word == "RELEASE" || (word == "PREPARE" && next_word == "TRANSACTION")))
        refuse(file, token_line[i], word " is not allowed in a plugin migration: the runner applies each one in a single transaction")
      else if (token_first[i] && word == "LOAD")
        refuse(file, token_line[i], "LOAD is not allowed in a plugin migration")
    }
  }
}

FNR == 1 && NR > 1 { check(previous_file, text); text = "" }
{ text = text $0 "\n"; previous_file = FILENAME }
END {
  if (NR > 0) check(previous_file, text)
  exit refused ? 1 : 0
}

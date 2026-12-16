//! A database span's query reduced to its shape, so the same query run with
//! other values groups as one, as Sentry's Queries module groups them.

use rustrak::services::query_shape::{group_of, of_span, shape};

fn s(sql: &str) -> String {
    shape(sql, None).unwrap_or_default()
}

fn pg(sql: &str) -> String {
    shape(sql, Some("postgresql")).unwrap_or_default()
}

fn mysql(sql: &str) -> String {
    shape(sql, Some("mysql")).unwrap_or_default()
}

/// A transaction-control wrapper is not a SQL query: it stays in the
/// waterfall but never gets a shape the Queries page would list.
#[test]
fn transaction_control_spans_are_not_queries() {
    assert_eq!(
        of_span(
            Some("db.transaction"),
            Some("db.transaction"),
            Some("postgresql")
        ),
        None
    );
    assert_eq!(
        of_span(
            Some("db.query"),
            Some("SELECT * FROM users WHERE id = 1"),
            Some("postgresql")
        ),
        Some("SELECT * FROM users WHERE id = %s".to_string())
    );
    assert_eq!(
        of_span(Some("db"), Some("SELECT 1"), None),
        Some("SELECT %s".to_string())
    );
}

#[test]
fn literals_become_placeholders() {
    assert_eq!(
        s("SELECT * FROM users WHERE id = 42 AND name = 'bob' AND active = true"),
        "SELECT * FROM users WHERE id = %s AND name = %s AND active = %s"
    );
}

#[test]
fn every_placeholder_style_reads_the_same() {
    for sql in [
        "SELECT * FROM users WHERE id = %s",
        "SELECT * FROM users WHERE id = $1",
        "SELECT * FROM users WHERE id = ?",
        "SELECT * FROM users WHERE id = :id",
    ] {
        assert_eq!(s(sql), "SELECT * FROM users WHERE id = %s", "{sql}");
    }
}

#[test]
fn a_list_of_values_collapses_to_one() {
    assert_eq!(
        s("SELECT count() FROM t WHERE a IN (%s, %s) AND b IN ($1, $2, $3)"),
        "SELECT count() FROM t WHERE a IN (%s) AND b IN (%s)"
    );
    assert_eq!(
        s("SELECT count() FROM t WHERE id IN (100, 101, 102)"),
        "SELECT count() FROM t WHERE id IN (%s)"
    );
    assert_eq!(
        s("INSERT INTO t (a, b) VALUES (1, 'x'), (2, 'y')"),
        "INSERT INTO t (..) VALUES (%s)"
    );
}

#[test]
fn comments_and_extra_whitespace_go() {
    assert_eq!(
        s("/* controller:orders */ SELECT *\n  FROM   orders -- by id\n WHERE id = 1"),
        "SELECT * FROM orders WHERE id = %s"
    );
}

#[test]
fn quoted_and_qualified_names_are_bare_and_column_lists_collapse() {
    assert_eq!(
        s(r#"SELECT "users"."id", "users"."name" FROM "users" WHERE "users"."id" = $1"#),
        "SELECT .. FROM users WHERE id = %s"
    );
}

#[test]
fn hex_and_uuids_are_values() {
    assert_eq!(
        s("SELECT * FROM files WHERE checksum = 0xDEADBEEF AND saved > {ts '2026-01-02 03:04:05'}"),
        "SELECT * FROM files WHERE checksum = %s AND saved > %s"
    );
    assert_eq!(
        s("DELETE FROM sessions WHERE id = 25670916-0893-11Ef-951c-d6111b55c015"),
        "DELETE FROM sessions WHERE id = %s"
    );
}

/// Sentry's Queries module lists every database query, transaction control
/// included, each by its shape.
#[test]
fn every_statement_has_a_shape_a_savepoint_by_its_kind_only() {
    assert_eq!(s("BEGIN"), "BEGIN");
    assert_eq!(s("SAVEPOINT sp_7f3a"), "SAVEPOINT %s");
    assert_eq!(s(r#"RELEASE SAVEPOINT "sp_7f3a""#), "RELEASE SAVEPOINT %s");
    assert_eq!(s("ROLLBACK TO SAVEPOINT sp_91"), "ROLLBACK TO SAVEPOINT %s");
    assert_eq!(shape("  ", None), None);
}

#[test]
fn keywords_read_the_same_in_any_case() {
    assert_eq!(
        s("select id from users where name in ('a', 'b') order by id"),
        "SELECT id FROM users WHERE name IN (%s) ORDER BY id"
    );
}

#[test]
fn quotes_and_dashes_inside_a_string_are_part_of_it() {
    assert_eq!(
        s(r"SELECT * FROM notes WHERE body = 'don\'t' AND tag = '--x' AND n = 'it''s'"),
        "SELECT * FROM notes WHERE body = %s AND tag = %s AND n = %s"
    );
    // A string cut short by the SDK still ends as a value.
    assert_eq!(
        s("SELECT * FROM notes WHERE body = 'cut sh"),
        "SELECT * FROM notes WHERE body = %s"
    );
}

#[test]
fn a_negative_number_is_a_value() {
    assert_eq!(
        s("SELECT * FROM readings WHERE celsius > -12.5 AND delta = -3"),
        "SELECT * FROM readings WHERE celsius > %s AND delta = %s"
    );
}

#[test]
fn mysql_reads_double_quotes_as_strings_and_hash_as_a_comment() {
    assert_eq!(
        mysql("DELETE FROM carts # stale\nWHERE owner = \"ana\""),
        "DELETE FROM carts WHERE owner = %s"
    );
}

#[test]
fn the_columns_an_update_sets_collapse() {
    assert_eq!(
        s("UPDATE users SET name = 'x', email = 'y' WHERE id = 1"),
        "UPDATE users SET .. WHERE id = %s"
    );
}

#[test]
fn runs_of_columns_collapse_around_expressions() {
    assert_eq!(
        s("SELECT a, b, count(*) AS n, c, d FROM t GROUP BY a"),
        "SELECT .., count(*) AS n, .. FROM t GROUP BY a"
    );
    assert_eq!(s("SELECT orders.* FROM orders"), "SELECT * FROM orders");
}

#[test]
fn a_cast_is_not_a_placeholder() {
    assert_eq!(
        s("SELECT * FROM events WHERE id = $1::uuid"),
        "SELECT * FROM events WHERE id = %s"
    );
}

#[test]
fn the_same_shape_is_the_same_group_and_another_is_not() {
    let a = group_of(&s("SELECT * FROM users WHERE id = 1"));
    let b = group_of(&s("SELECT * FROM users WHERE id = 2"));
    let c = group_of(&s("SELECT * FROM orders WHERE id = 1"));
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn a_trailing_semicolon_is_not_part_of_the_shape() {
    assert_eq!(
        s("SELECT * FROM t WHERE id = 1;"),
        "SELECT * FROM t WHERE id = %s"
    );
}

/// Django names a server-side cursor per call (`.iterator()` on Postgres).
#[test]
fn a_cursors_name_is_a_value() {
    assert_eq!(
        s(r#"DECLARE "_django_curs_1_sync_3" NO SCROLL CURSOR WITH HOLD FOR SELECT * FROM t"#),
        "DECLARE %s NO SCROLL CURSOR WITH HOLD FOR SELECT * FROM t"
    );
    assert_eq!(
        s(r#"FETCH FORWARD 2000 FROM "_django_curs_1_sync_3""#),
        "FETCH FORWARD %s FROM %s"
    );
    assert_eq!(s(r#"CLOSE "_django_curs_1_sync_3""#), "CLOSE %s");
}

#[test]
fn an_insert_keeps_its_column_list_whole() {
    assert_eq!(
        s("INSERT INTO a (b, c, d, e) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"),
        "INSERT INTO a (..) VALUES (%s) ON CONFLICT DO NOTHING"
    );
}

/// As Sentry: one column set is kept, so is a list with an expression in it.
#[test]
fn an_update_collapses_only_a_plain_list_of_columns() {
    assert_eq!(
        s("UPDATE users SET name = $1 WHERE id = $2"),
        "UPDATE users SET name = %s WHERE id = %s"
    );
    assert_eq!(
        s("UPDATE t SET a = 1, b = b + 1 WHERE id = 2"),
        "UPDATE t SET a = %s, b = b + %s WHERE id = %s"
    );
}

#[test]
fn spacing_around_operators_and_commas_reads_the_same() {
    assert_eq!(
        s("SELECT * FROM t WHERE id=1 AND n>=2 AND f(a,b) <> 3"),
        s("SELECT * FROM t WHERE id = 7 AND n >= 8 AND f(a, b)<>9")
    );
    assert_eq!(
        s("SELECT * FROM t WHERE id=1"),
        "SELECT * FROM t WHERE id = %s"
    );
}

#[test]
fn dollar_quoted_strings_are_values() {
    assert_eq!(
        s("SELECT * FROM notes WHERE body = $$it's -- not a comment$$ AND id = $1"),
        "SELECT * FROM notes WHERE body = %s AND id = %s"
    );
    assert_eq!(
        s("SELECT * FROM notes WHERE body = $tag$a $$ b$tag$"),
        "SELECT * FROM notes WHERE body = %s"
    );
}

#[test]
fn a_comment_marker_inside_a_quoted_name_is_part_of_the_name() {
    assert_ne!(
        s(r#"SELECT * FROM "orders--archive" WHERE id = 1"#),
        s(r#"SELECT * FROM "orders--active" WHERE id = 1"#)
    );
    assert_ne!(
        mysql("SELECT * FROM `orders--archive` WHERE id = 1"),
        mysql("SELECT * FROM `orders--active` WHERE id = 1")
    );
    // Outside the name it still is a comment.
    assert_eq!(
        s(r#"SELECT * FROM "orders" -- by id"#),
        "SELECT * FROM orders"
    );
}

#[test]
fn dollars_inside_a_string_or_comment_open_nothing() {
    assert_eq!(
        s("SELECT * FROM notes WHERE body = 'costs $$5' AND id = 1"),
        "SELECT * FROM notes WHERE body = %s AND id = %s"
    );
    assert_ne!(
        s("SELECT '$$' FROM users WHERE id=1"),
        s("SELECT '$$' FROM orders WHERE id=1")
    );
    assert_eq!(
        s("SELECT * FROM t /* $$ */ WHERE id = 1 -- $tag$\n AND a = 2"),
        "SELECT * FROM t WHERE id = %s AND a = %s"
    );
    assert_eq!(
        s(r#"SELECT "a$$b" FROM t WHERE x = $$v$$"#),
        r#"SELECT "a$$b" FROM t WHERE x = %s"#
    );
}

#[test]
fn text_beyond_ascii_reads_without_breaking() {
    assert_eq!(
        s("SELECT café FROM t WHERE id = $1 AND n = 'ñandú $$' AND p > 2€"),
        "SELECT café FROM t WHERE id = %s AND n = %s AND p > %s€"
    );
}

#[test]
fn postgresql_escapes_with_a_backslash_only_in_an_escape_string() {
    // `'C:\'` ends at its second quote: the next string's `$$` is text.
    assert_ne!(
        pg(r"SELECT 'C:\' || '$$' FROM users WHERE id=1"),
        pg(r"SELECT 'C:\' || '$$' FROM orders WHERE id=1")
    );
    assert_eq!(
        pg(r"SELECT * FROM t WHERE p = 'C:\' AND id = 1"),
        "SELECT * FROM t WHERE p = %s AND id = %s"
    );
    assert_eq!(
        pg(r"SELECT * FROM t WHERE p = E'it\'s' AND id = 1"),
        "SELECT * FROM t WHERE p = %s AND id = %s"
    );
    assert_eq!(
        mysql(r"SELECT * FROM t WHERE p = 'it\'s' AND id = 1"),
        "SELECT * FROM t WHERE p = %s AND id = %s"
    );
}

#[test]
fn a_dollar_inside_a_name_opens_nothing() {
    assert_ne!(
        s("SELECT * FROM foo$$bar$$ WHERE id=1"),
        s("SELECT * FROM foo$$baz$$ WHERE id=1")
    );
    assert_eq!(s("SELECT $$a$$, $$b$$ FROM t"), "SELECT %s, %s FROM t");
}

#[test]
fn no_query_breaks_the_reader() {
    // Every text of up to three of the characters the readers treat apart,
    // multibyte ones among them: a panic here is a span lost at ingest.
    let alphabet = [
        '$', '\'', '"', '`', 'é', '€', '—', 'a', '-', '/', '*', '\\', 'E', ' ', '1', '#',
    ];
    let mut texts = vec![String::new()];
    for _ in 0..3 {
        let longer: Vec<String> = texts
            .iter()
            .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{c}")))
            .collect();
        texts.extend(longer);
        texts.dedup();
    }
    for text in &texts {
        for system in [None, Some("postgresql"), Some("mysql")] {
            shape(&format!("SELECT {text} FROM t"), system);
        }
    }
}

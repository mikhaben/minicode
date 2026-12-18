use minicode_editor::search::{
    SearchQuery, counter_label, find_all, find_next, replace_all, replace_next, scroll_for_match,
    selection_matches,
};
use minicode_editor::{Document, EditorModel, Selection};

fn query(search: &str) -> SearchQuery {
    SearchQuery {
        search: search.into(),
        ..SearchQuery::default()
    }
}

#[test]
fn literal_backslash_n_matches_a_backslash_and_an_n() {
    let text = "a\\nb\nc";
    let found = find_all(&query("\\n"), text, None);
    assert_eq!(found.ranges, vec![1..3]);
}

#[test]
fn twelve_hundred_matches_show_999_plus() {
    let text = "x ".repeat(1200);
    let q = query("x");
    let found = find_all(&q, &text, Some(999));
    assert!(found.capped);
    assert_eq!(counter_label(&q, &found, 5000..5000), "999+");
    assert_eq!(counter_label(&q, &found, 2..3), "2 of 999+");
}

#[test]
fn whole_word_skips_foobar() {
    let q = SearchQuery {
        whole_word: true,
        ..query("foo")
    };
    assert_eq!(find_all(&q, "foobar foo", None).ranges, vec![7..10]);
}

#[test]
fn literal_search_normalizes_compatibility_characters_as_codemirror_does() {
    assert_eq!(find_all(&query("fi"), "ﬁ", None).ranges, vec![0..3]);
    assert_eq!(find_all(&query("é"), "e\u{301}", None).ranges, vec![0..3]);
    let exact = SearchQuery {
        case_sensitive: true,
        ..query("fi")
    };
    assert_eq!(find_all(&exact, "ﬁ", None).ranges, vec![0..3]);
}

#[test]
fn replacing_a_partial_normalized_character_does_not_delete_its_other_letters() {
    let mut model = EditorModel::new("ﬁ f");
    let q = SearchQuery {
        replace: "x".into(),
        ..query("f")
    };
    assert_eq!(replace_all(&mut model, &q), 1);
    assert_eq!(model.text(), "ﬁ x");
}

#[test]
fn regex_line_starts_are_real_matches_and_can_be_replaced() {
    let q = SearchQuery {
        regexp: true,
        replace: ">".into(),
        ..query("^")
    };
    assert_eq!(find_all(&q, "a\nb", None).ranges, vec![0..0, 2..2]);
    let mut model = EditorModel::new("a\nb");
    assert_eq!(replace_all(&mut model, &q), 2);
    assert_eq!(model.text(), ">a\n>b");
}

#[test]
fn regex_word_shorthand_keeps_javascripts_ascii_character_set() {
    let q = SearchQuery {
        regexp: true,
        ..query("\\w+")
    };
    assert_eq!(find_all(&q, "é abc", None).ranges, vec![3..6]);
}

#[test]
fn regex_lookahead_and_js_replacement_groups() {
    let q = SearchQuery {
        regexp: true,
        replace: "$2-$1 [$&] $$".into(),
        ..query("(a)(b)(?=c)")
    };
    let mut model = EditorModel::new("abc abd");
    assert_eq!(find_all(&q, &model.text(), None).ranges, vec![0..2]);
    replace_all(&mut model, &q);
    assert_eq!(model.text(), "b-a [ab] $c abd");
}

#[test]
fn regex_replacement_keeps_codemirrors_unmatched_and_three_digit_groups() {
    let q = SearchQuery {
        regexp: true,
        replace: "$1:$2".into(),
        ..query("(a)?(b)")
    };
    let mut model = EditorModel::new("b");
    replace_all(&mut model, &q);
    assert_eq!(model.text(), "undefined:b");
    let q = SearchQuery {
        regexp: true,
        replace: "$100".into(),
        ..query(&"(a)".repeat(100))
    };
    let mut model = EditorModel::new(&"a".repeat(100));
    replace_all(&mut model, &q);
    assert_eq!(model.text(), "a");
}

#[test]
fn invalid_regex_is_reported() {
    let q = SearchQuery {
        regexp: true,
        ..query("(")
    };
    let found = find_all(&q, "(", None);
    assert_eq!(counter_label(&q, &found, 0..0), "Invalid regex");
}

#[test]
fn case_insensitive_by_default_and_sensitive_on_request() {
    assert_eq!(find_all(&query("ab"), "AB ab", None).ranges.len(), 2);
    let sensitive = SearchQuery {
        case_sensitive: true,
        ..query("ab")
    };
    assert_eq!(find_all(&sensitive, "AB ab", None).ranges, vec![3..5]);
    assert_eq!(find_all(&query("é"), "É é", None).ranges.len(), 2);
}

#[test]
fn replace_all_is_one_undo_step() {
    let mut model = EditorModel::new("a a a");
    let q = SearchQuery {
        replace: "bb".into(),
        ..query("a")
    };
    assert_eq!(replace_all(&mut model, &q), 3);
    assert_eq!(model.text(), "bb bb bb");
    assert!(model.undo());
    assert_eq!(model.text(), "a a a");
}

#[test]
fn next_wraps_and_replace_next_moves_on() {
    let mut model = EditorModel::new("x a x a");
    model.set_selection(Selection::cursor(5));
    let q = SearchQuery {
        replace: "b".into(),
        ..query("a")
    };
    assert_eq!(find_next(&mut model, &q, false), Some(6..7));
    assert_eq!(find_next(&mut model, &q, false), Some(2..3));
    assert_eq!(find_next(&mut model, &q, true), Some(6..7));
    assert!(replace_next(&mut model, &q));
    assert_eq!(model.text(), "x a x b");
    assert_eq!(model.selection(), Selection::new(2, 3));
}

#[test]
fn selection_matches_mark_other_whole_words() {
    let doc = Document::from_text("foo bar foo foobar");
    assert_eq!(selection_matches(&doc, 0..3, 0..doc.len()), vec![8..11]);
    assert_eq!(
        selection_matches(&doc, 4..7, 0..doc.len()),
        Vec::<std::ops::Range<usize>>::new()
    );
}

#[test]
fn scroll_keeps_a_visible_match_and_centres_a_hidden_one() {
    assert_eq!(scroll_for_match(300.0, 320.0, 100.0, 500.0), 100.0);
    assert_eq!(scroll_for_match(110.0, 130.0, 100.0, 500.0), 86.0);
    assert_eq!(scroll_for_match(2000.0, 2020.0, 100.0, 500.0), 1760.0);
}

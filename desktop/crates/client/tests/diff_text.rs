use minicode_app_client::rules::diff::Utf16Text;

#[test]
fn a_utf16_offset_after_an_emoji_maps_to_the_byte_after_its_four_bytes() {
    let text = "a😀b";
    assert_eq!(Utf16Text::byte_offset(text, 1), 1);
    assert_eq!(Utf16Text::byte_offset(text, 3), 5);
    assert_eq!(&text[Utf16Text::byte_offset(text, 3)..], "b");
    assert_eq!(Utf16Text::byte_offset(text, 9), text.len());
}

#[test]
fn a_newline_position_belongs_to_the_line_it_ends() {
    let text = Utf16Text::new("one\n😀\n");
    assert_eq!((text.line_at(3).number, text.line_at(4).number), (1, 2));
    let last = text.line(3);
    assert_eq!((last.from, last.to), (7, 7));
    assert_eq!(text.slice_string(4, 6), "😀");
}

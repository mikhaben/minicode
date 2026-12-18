use minicode_app_client::rules::worktrees::temporary_worktree_branch_name;

#[test]
fn a_temporary_worktree_branch_takes_eight_id_characters_or_the_time() {
    assert_eq!(
        temporary_worktree_branch_name("12345678-90AB-cdef-1234-567890abcdef", 0),
        "mc/12345678"
    );
    assert_eq!(
        temporary_worktree_branch_name("AB-CD-ef", 0),
        "mc/abcdef",
        "separators are dropped and letters lowered"
    );
    assert_eq!(
        temporary_worktree_branch_name("---", 1_700_000_000_000),
        "mc/loyw3v28",
        "an id with no letters or digits falls back to the time in base 36, as Date.now().toString(36)"
    );
}

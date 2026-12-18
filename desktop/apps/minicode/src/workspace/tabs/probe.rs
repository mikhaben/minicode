thread_local! {
    pub(crate) static HIDDEN_IDLE_ORB_LEFT_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

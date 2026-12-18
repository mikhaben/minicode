
pub fn id() -> u32 {
    7
}

#[cfg(test)]
mod tests {
    #[test]
    fn id_is_seven() {
        assert_eq!(super::id(), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn id_waits_for_nothing() {}
}

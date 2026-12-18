pub fn titles(
    working: bool,
    items: impl IntoIterator<Item = (String, bool)>,
) -> (Vec<String>, usize) {
    if working {
        return (Vec::new(), 0);
    }
    let (agents, others): (Vec<_>, Vec<_>) = items.into_iter().partition(|(_, agent)| *agent);
    let count = agents.len();
    let titles = agents.into_iter().chain(others).map(|(title, _)| title);
    (titles.collect(), count)
}

pub fn changed<T: PartialEq + Clone>(reported: &mut T, now: T) -> Option<T> {
    if *reported == now {
        return None;
    }
    reported.clone_from(&now);
    Some(now)
}

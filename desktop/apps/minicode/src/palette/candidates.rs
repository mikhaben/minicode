use super::*;

impl PaletteSearch {
    pub fn candidates(&self, commands: bool) -> Vec<Row> {
        if !commands {
            return Vec::new();
        }
        let mut rows = vec![Row {
            label: "Reload Minicode".into(),
            detail: String::new(),
            target: Picked::Command("View: Reload".into()),
            icon: PaletteIcon::Glyph(minicode_ui::icon::HugeIcon::RefreshCw.into()),
        }];
        if self.can_fork_active {
            rows.push(Row {
                label: "Fork chat".into(),
                detail: String::new(),
                target: Picked::Command("Session: Fork".into()),
                icon: PaletteIcon::Glyph(minicode_ui::icon::HugeIcon::GitBranch.into()),
            });
        }
        rows
    }
}

pub fn recency_bonus(updated_at: i64, now: i64) -> i64 {
    if updated_at <= 0 {
        return 0;
    }
    let age = now.saturating_sub(updated_at).max(0) as f64;
    let week = 7. * 24. * 60. * 60. * 1000.;
    (24. * (1. - age.min(week) / week)).round() as i64
}

pub fn recency_decay(updated_at: i64, now: i64) -> i64 {
    if updated_at <= 0 {
        return 0;
    }
    let age_ms = now.saturating_sub(updated_at).max(0) as f64;
    let half_life_ms = 14. * 24. * 60. * 60. * 1000.;
    (50_000. * 0.5_f64.powf(age_ms / half_life_ms)).round() as i64
}

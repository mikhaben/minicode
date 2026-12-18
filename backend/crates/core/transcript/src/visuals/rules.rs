use super::{VisualError, check_svg};
use minicode_protocol::visuals::{
    BLOCKS, ChartBlock, ChartType, Component, SERIES, SVG_BYTES, StatsBlock, VisualSpec,
};

pub fn check(spec: &VisualSpec) -> Result<(), VisualError> {
    let mut count = 0;
    for (index, block) in spec.blocks.iter().enumerate() {
        let path = format!("blocks[{index}]");
        count += 1;
        match block {
            Component::Row(row) => {
                at_least(&row.blocks, 2, &format!("{path}.blocks"))?;
                for (child_index, child) in row.blocks.iter().enumerate() {
                    count += 1;
                    check_nested(child, &format!("{path}.blocks[{child_index}]"))?;
                }
            }
            leaf => check_leaf(leaf, &path)?,
        }
    }
    if count > BLOCKS {
        return Err(VisualError::limit(
            "blocks",
            "visual_blocks",
            BLOCKS as u64,
            count as u64,
        ));
    }
    Ok(())
}

fn at_least<T>(items: &[T], min: usize, path: &str) -> Result<(), VisualError> {
    if items.len() >= min {
        return Ok(());
    }
    let noun = if min == 1 { "item" } else { "items" };
    Err(VisualError::invalid(
        path,
        format!("needs at least {min} {noun}, has {}", items.len()),
    ))
}

fn check_nested(block: &Component, path: &str) -> Result<(), VisualError> {
    match block {
        Component::Row(_) => Err(VisualError::invalid(
            path,
            "a row holds no row: rows nest one level; put this row at the top level",
        )),
        leaf => check_leaf(leaf, path),
    }
}

fn check_leaf(block: &Component, path: &str) -> Result<(), VisualError> {
    match block {
        Component::Stats(stats) => check_stats(stats, path),
        Component::Meters(meters) => {
            at_least(&meters.meters, 1, &format!("{path}.meters"))?;
            for (index, meter) in meters.meters.iter().enumerate() {
                let at = format!("{path}.meters[{index}]");
                if meter.max <= 0.0 {
                    return Err(VisualError::invalid(
                        &format!("{at}.max"),
                        format!("must be above 0, is {}", meter.max),
                    ));
                }
                if let Some(mark) = meter.mark
                    && !(0.0..=meter.max).contains(&mark)
                {
                    return Err(VisualError::invalid(
                        &format!("{at}.mark"),
                        format!("must be from 0 to max {}, is {mark}", meter.max),
                    ));
                }
            }
            Ok(())
        }
        Component::Chart(chart) => check_chart(chart, path),
        Component::Svg(svg) => check_drawing(&svg.svg, &format!("{path}.svg")),
        Component::Callout(_) | Component::Row(_) => Ok(()),
        Component::Unknown(unknown) => Err(VisualError::invalid(
            &format!("{path}.kind"),
            format!("unknown kind {}", unknown.kind),
        )),
    }
}

fn check_stats(stats: &StatsBlock, path: &str) -> Result<(), VisualError> {
    at_least(&stats.tiles, 1, &format!("{path}.tiles"))?;
    for (index, tile) in stats.tiles.iter().enumerate() {
        if tile.spark.len() == 1 {
            return Err(VisualError::invalid(
                &format!("{path}.tiles[{index}].spark"),
                "a sparkline needs at least 2 values, has 1",
            ));
        }
    }
    Ok(())
}

fn check_chart(chart: &ChartBlock, path: &str) -> Result<(), VisualError> {
    at_least(&chart.labels, 1, &format!("{path}.labels"))?;
    at_least(&chart.series, 1, &format!("{path}.series"))?;
    let labels = chart.labels.len();
    for (index, series) in chart.series.iter().enumerate() {
        if series.values.len() != labels {
            return Err(VisualError::invalid(
                &format!("{path}.series[{index}].values"),
                format!(
                    "series \"{}\" has {} values for {labels} labels; give one value per label",
                    series.name,
                    series.values.len()
                ),
            ));
        }
    }
    let donut = chart.chart == ChartType::Donut;
    for (index, series) in chart.series.iter().enumerate() {
        let at = format!("{path}.series[{index}]");
        if !donut && let Some(below) = series.values.iter().position(|value| *value < 0.0) {
            return Err(VisualError::invalid(
                &format!("{at}.values[{below}]"),
                "a bar, line or area value is 0 or more",
            ));
        }
        if donut && series.color.is_some() {
            return Err(VisualError::invalid(
                &format!("{at}.color"),
                "a donut colours its slices: give sliceColors, one per label",
            ));
        }
        if !donut && !series.slice_colors.is_empty() {
            return Err(VisualError::invalid(
                &format!("{at}.sliceColors"),
                "only a donut has slices; give this series one color",
            ));
        }
        if donut && !series.slice_colors.is_empty() && series.slice_colors.len() != labels {
            return Err(VisualError::invalid(
                &format!("{at}.sliceColors"),
                format!(
                    "has {} colours for {labels} slices; give one per label",
                    series.slice_colors.len()
                ),
            ));
        }
    }
    let stackable = matches!(chart.chart, ChartType::Bar | ChartType::HorizontalBar);
    if chart.stacked.is_some() && !stackable {
        return Err(VisualError::invalid(
            &format!("{path}.stacked"),
            "only a bar or horizontalBar chart stacks",
        ));
    }
    match chart.chart {
        ChartType::Line | ChartType::Area if labels < 2 => Err(VisualError::invalid(
            &format!("{path}.labels"),
            format!("a line or area chart needs at least 2 labels, has {labels}"),
        )),
        ChartType::Donut => check_donut(chart, path),
        _ => Ok(()),
    }
}

fn check_donut(chart: &ChartBlock, path: &str) -> Result<(), VisualError> {
    if chart.series.len() != 1 {
        return Err(VisualError::invalid(
            &format!("{path}.series"),
            format!(
                "a donut has exactly one series, has {}; its labels name the slices",
                chart.series.len()
            ),
        ));
    }
    if chart.labels.len() > SERIES {
        return Err(VisualError::limit(
            &format!("{path}.labels"),
            "visual_donut_slices",
            SERIES as u64,
            chart.labels.len() as u64,
        ));
    }
    if chart.reference.is_some() {
        return Err(VisualError::invalid(
            &format!("{path}.reference"),
            "a donut has no reference line",
        ));
    }
    let values = &chart.series[0].values;
    if let Some(index) = values.iter().position(|value| *value < 0.0) {
        return Err(VisualError::invalid(
            &format!("{path}.series[0].values[{index}]"),
            "a donut slice is 0 or more",
        ));
    }
    if values.iter().sum::<f64>() <= 0.0 {
        return Err(VisualError::invalid(
            &format!("{path}.series[0].values"),
            "a donut's values add up to more than 0",
        ));
    }
    Ok(())
}

fn check_drawing(svg: &str, path: &str) -> Result<(), VisualError> {
    if svg.len() > SVG_BYTES {
        return Err(VisualError::limit(
            path,
            "visual_svg_bytes",
            SVG_BYTES as u64,
            svg.len() as u64,
        ));
    }
    check_svg(svg).map_err(|message| VisualError::invalid(path, message))
}

use minicode_native::files::preview::{MAX_ZOOM, MIN_ZOOM, Zoom};

#[test]
fn zoom_steps_by_half_again_from_actual_size_and_stops_at_its_limits() {
    assert_eq!(Zoom::Fit.zoom_in(), Zoom::Scale(1.5));
    assert_eq!(Zoom::Fit.zoom_out(), Zoom::Scale(1. / 1.5));
    let mut zoom = Zoom::Fit;
    for _ in 0..20 {
        zoom = zoom.zoom_in();
    }
    assert_eq!(zoom, Zoom::Scale(MAX_ZOOM));
    for _ in 0..40 {
        zoom = zoom.zoom_out();
    }
    assert_eq!(zoom, Zoom::Scale(MIN_ZOOM));
    assert_eq!(Zoom::Scale(MIN_ZOOM).label(), "10%");
    assert_eq!(Zoom::Fit.toggled(), Zoom::Scale(1.));
    assert_eq!(Zoom::Scale(3.).toggled(), Zoom::Fit);
}

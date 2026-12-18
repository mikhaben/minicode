use super::*;

#[test]
fn stepped_rings_land_on_the_directly_computed_ring() {
    let mut pen = Pen::new(Nib::Soft, 34.);
    pen.ring_dots(Ring::arc(0.8, 36., 0.5, 5.), 1., 1.);
    let n = pen.dots.len() - 1;
    for (i, dot) in pen.dots.iter().enumerate() {
        let a = 0.5 + 5. * i as f64 / n as f64;
        let direct = [a.cos() * 0.8, 0., a.sin() * 0.8];
        assert!((0..3).all(|k| (dot.p[k] - direct[k]).abs() < 1e-12), "{i}");
    }
}

#[test]
fn a_comet_draws_separate_dots_that_never_stack_into_a_soft_blob() {
    for family in [OrbFamily::Dots, OrbFamily::Lattice] {
        for size in [20., 34., 64.] {
            for (tilt, speed, lag, r0) in [
                (0.95, 1.4, 1.3, 2.6),
                (0.5, 0.8, 1., 1.7),
                (0.95, 1.4, 1.3, 2.4),
            ] {
                let mut pen = Pen::new(Nib::Soft, size);
                pen.cam(0., tilt);
                let steps = pen.n(7., 3);
                comet(
                    &mut pen,
                    |back| orbit_ring(1.7, back, speed, lag, 0.9),
                    steps,
                    r0,
                );
                let mut out = Prims::default();
                pen.resolve_into(
                    family,
                    Ink::default(),
                    pen_scale(family, size).radius,
                    &mut out,
                );
                for (i, p) in out.dots.iter().enumerate() {
                    for q in &out.dots[i + 1..] {
                        let apart = ((p.x - q.x).powi(2) + (p.y - q.y).powi(2)).sqrt();
                        assert!(
                            apart >= p.r + q.r,
                            "{family:?} at {size} px: comet dots {apart} apart with radii {} and {}",
                            p.r,
                            q.r
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_steady_dot_keeps_its_size_at_every_depth() {
    let mut pen = Pen::new(Nib::Soft, 34.);
    pen.steady_dot([0., 0., -1.], 1., 1.);
    pen.steady_dot([0., 0., 1.], 1., 1.);
    let mut out = Prims::default();
    pen.resolve_into(OrbFamily::Dots, Ink::default(), 15., &mut out);
    assert_eq!(out.dots[0].r, out.dots[1].r);
    assert!(
        out.dots[0].a < out.dots[1].a,
        "depth still dims the far dot"
    );
}

#[test]
fn the_cached_fibonacci_sphere_matches_its_formula() {
    for n in [16, 34, 58, FIB_MAX] {
        let cached = fib_points(n);
        assert_eq!(cached.len(), n);
        assert!(cached.iter().enumerate().all(|(i, p)| *p == fib(i, n)));
    }
}

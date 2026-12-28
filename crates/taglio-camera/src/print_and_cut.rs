//! Placing a job on material that already carries printed or engraved registration marks.
use crate::{CameraError, Result};
use taglio_document::PrintAndCut;
use taglio_geometry::{Affine, Vec2, warp};

/// Marks closer together than this give an unreliable rotation.
pub const MIN_SEPARATION_MM: f64 = 20.0;
/// Printers and materials stretch by a few percent at most; more means a wrong mark.
pub const MAX_SCALE_ERROR: f64 = 0.1;

#[derive(Debug, Clone, PartialEq)]
pub struct PrintAndCutOptions {
    pub min_separation_mm: f64,
    /// Largest accepted difference of the scale from 1.
    pub max_scale_error: f64,
    /// The material lies face down: mirror the design across the line through the marks.
    pub reflect: bool,
}
impl Default for PrintAndCutOptions {
    fn default() -> Self {
        Self { min_separation_mm: MIN_SEPARATION_MM, max_scale_error: MAX_SCALE_ERROR, reflect: false }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct PrintAndCutFit {
    /// Design to machine coordinates.
    pub transform: Affine,
    /// Scale contained in the transform; 1 if scaling is not allowed.
    pub scale: f64,
    /// Distance between the marks on the machine divided by that in the design.
    pub measured_scale: f64,
    pub rotation_deg: f64,
    /// Movement of the design origin.
    pub translation: Vec2,
    /// Remaining distance of each mark from its target.
    pub residual_mm: f64,
    /// Distance between the marks on the machine.
    pub separation_mm: f64,
    pub reflected: bool,
}
pub fn print_and_cut(p: &PrintAndCut, o: &PrintAndCutOptions) -> Result<PrintAndCutFit> {
    let fail = |m: String| Err(CameraError::PrintAndCut(m));
    let ([Some(a), Some(b)], [Some(c), Some(d)]) = (p.design_targets, p.machine_targets) else {
        return fail("set both marks in the design and both positions on the machine first".into());
    };
    if ![a, b, c, d].iter().all(|p| p.is_finite()) {
        return fail("a mark position is not a number; set it again".into());
    }
    let (design, machine) = (a.distance(b), c.distance(d));
    for (what, v) in [("in the design", design), ("on the machine", machine)] {
        if v < o.min_separation_mm.max(1e-6) {
            return fail(format!(
                "the marks {what} are only {v:.1} mm apart; at least {:.0} mm are needed for a reliable rotation",
                o.min_separation_mm
            ));
        }
    }
    let measured = machine / design;
    if (measured - 1.0).abs() > o.max_scale_error {
        return fail(format!(
            "the marks on the machine are {:.1} % of their distance in the design; check that the right marks were used",
            measured * 100.0
        ));
    }
    let fit = warp::two_point([a, b], [c, d], p.allow_scaling).map_err(|e| CameraError::PrintAndCut(e.to_string()))?;
    let transform = if o.reflect { fit * warp::mirror(a, b).map_err(|e| CameraError::PrintAndCut(e.to_string()))? } else { fit };
    let k = fit.as_coeffs();
    Ok(PrintAndCutFit {
        transform,
        scale: k[0].hypot(k[1]),
        measured_scale: measured,
        rotation_deg: k[1].atan2(k[0]).to_degrees(),
        translation: transform.translation(),
        residual_mm: (transform * a).distance(c).max((transform * b).distance(d)),
        separation_mm: machine,
        reflected: o.reflect,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use taglio_geometry::Point;
    fn marks(m: [(f64, f64); 2], scaling: bool) -> PrintAndCut {
        PrintAndCut {
            enabled: true,
            design_targets: [Some(Point::new(0., 0.)), Some(Point::new(100., 0.))],
            machine_targets: m.map(|p| Some(p.into())),
            allow_scaling: scaling,
        }
    }
    #[test]
    fn with_and_without_scaling() {
        let r = 30f64.to_radians();
        let m = [(10., 20.), (10. + 102. * r.cos(), 20. + 102. * r.sin())];
        let s = print_and_cut(&marks(m, true), &Default::default()).unwrap();
        assert!((s.scale - 1.02).abs() < 1e-9 && (s.rotation_deg - 30.0).abs() < 1e-9 && s.residual_mm < 1e-9);
        assert!((s.translation - Vec2::new(10., 20.)).hypot() < 1e-9 && (s.separation_mm - 102.0).abs() < 1e-9);
        let n = print_and_cut(&marks(m, false), &Default::default()).unwrap();
        // The 2 mm difference is shared by both marks.
        assert!((n.scale - 1.0).abs() < 1e-9 && (n.residual_mm - 1.0).abs() < 1e-9 && (n.measured_scale - 1.02).abs() < 1e-9);
        assert!(s.transform.determinant() > 0.0 && n.transform.determinant() > 0.0);
    }
    #[test]
    fn reflection_only_on_request() {
        let m = marks([(50., 50.), (50., 150.)], false);
        let f = print_and_cut(&m, &PrintAndCutOptions { reflect: true, ..Default::default() }).unwrap();
        assert!(f.reflected && f.transform.determinant() < 0.0 && f.residual_mm < 1e-9);
        let plain = print_and_cut(&m, &Default::default()).unwrap();
        let q = Point::new(30.0, 10.0);
        assert!((plain.transform * q).distance(Point::new(40.0, 80.0)) < 1e-9 && (f.transform * q).distance(Point::new(60.0, 80.0)) < 1e-9);
    }
    #[test]
    fn unusable_marks() {
        let msg = |p: &PrintAndCut| print_and_cut(p, &Default::default()).unwrap_err().to_string();
        let mut p = marks([(0., 0.), (100., 0.)], true);
        p.design_targets = [Some(Point::ZERO), Some(Point::new(15.0, 0.0))];
        assert!(msg(&p).contains("20 mm"));
        assert!(msg(&marks([(0., 0.), (5., 0.)], true)).contains("on the machine"));
        assert!(msg(&marks([(0., 0.), (150., 0.)], true)).contains("150.0 %"));
        assert!(msg(&marks([(0., 0.), (150., 0.)], false)).contains("right marks"));
        assert!(msg(&PrintAndCut::default()).contains("both marks"));
        assert!(msg(&marks([(f64::NAN, 0.), (150., 0.)], false)).contains("not a number"));
    }
}

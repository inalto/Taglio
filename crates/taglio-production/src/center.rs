//! Finding the middle of round and rectangular parts from touched points.
use crate::{ProductionError, Result};
use taglio_geometry::Point;

/// Circle through three points on the rim: centre and radius.
pub fn circle_from_3(a: Point, b: Point, c: Point) -> Result<(Point, f64)> {
    let (u, v) = (b - a, c - a);
    let d = 2.0 * u.cross(v);
    let size = u.hypot().max(v.hypot()).max((c - b).hypot());
    // Below about half a degree the smallest measuring error moves the centre by centimetres.
    if !(d.abs() > size * size * 0.01) {
        return Err(ProductionError::Rejected("the three points are too close together or on one line; spread them around the rim".into()));
    }
    let (uu, vv) = (u.hypot2(), v.hypot2());
    let o = taglio_geometry::Vec2::new((v.y * uu - u.y * vv) / d, (u.x * vv - v.x * uu) / d);
    Ok((a + o, o.hypot()))
}
/// Middle between two opposite corners.
pub fn center_of_corners(a: Point, b: Point) -> Result<Point> {
    if !(a.distance(b) > 0.1) {
        return Err(ProductionError::Rejected("the two corners are the same point; pick opposite corners".into()));
    }
    Ok(a.midpoint(b))
}
/// Middle of a part from one point on each of its four edges, given as opposite pairs. The part
/// may be turned: the pairs define two bands and `angle_deg` is the direction of the first edges.
pub fn center_of_edges(first: [Point; 2], second: [Point; 2], angle_deg: f64) -> Result<Point> {
    let along = taglio_geometry::Vec2::from_angle(angle_deg.to_radians());
    let across = taglio_geometry::Vec2::new(-along.y, along.x);
    let mid = |p: [Point; 2], d: taglio_geometry::Vec2| {
        let (a, b) = (p[0].to_vec2().dot(d), p[1].to_vec2().dot(d));
        if (a - b).abs() > 0.1 {
            Ok((a + b) / 2.0)
        } else {
            Err(ProductionError::Rejected("two of the points lie on the same edge; pick opposite edges".into()))
        }
    };
    Ok((across * mid(first, across)? + along * mid(second, along)?).to_point())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centres() {
        let c = Point::new(12.0, -7.0);
        let on = |deg: f64| c + taglio_geometry::Vec2::from_angle(deg.to_radians()) * 25.0;
        let (p, r) = circle_from_3(on(10.0), on(100.0), on(250.0)).unwrap();
        assert!(p.distance(c) < 1e-9 && (r - 25.0).abs() < 1e-9);
        assert!(circle_from_3(on(0.0), on(0.5), on(1.0)).is_err() && circle_from_3(c, c, on(3.0)).is_err());
        assert!(circle_from_3(Point::new(f64::NAN, 0.0), on(0.5), on(100.0)).is_err());
        assert_eq!(center_of_corners(Point::ZERO, Point::new(10.0, 4.0)).unwrap(), Point::new(5.0, 2.0));
        assert!(center_of_corners(c, c).is_err());
        // A 40 x 20 part turned by 30 degrees around `c`.
        let m = taglio_geometry::Affine::translate(c.to_vec2()) * taglio_geometry::Affine::rotate(30f64.to_radians());
        let q = |x: f64, y: f64| m * Point::new(x, y);
        let e = center_of_edges([q(3.0, -10.0), q(-8.0, 10.0)], [q(-20.0, 4.0), q(20.0, 1.0)], 30.0).unwrap();
        assert!(e.distance(c) < 1e-9);
        assert!(center_of_edges([q(3.0, 10.0), q(-8.0, 10.0)], [q(-20.0, 4.0), q(20.0, 1.0)], 30.0).is_err());
    }
}

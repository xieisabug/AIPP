use super::{points, LIVE_SCALE};
use crate::cua::geometry::Viewport;

#[test]
fn test_cua_retina_bar_and_capture_use_the_same_point_space() {
    let work = Viewport { origin: [0, 60], size: [2880, 1740], scale: 2.0 };
    assert_eq!(points(work.bar(134.0).unwrap(), work.scale), [653., 817., 134., 56.]);
    assert_eq!(points([0, 0, 1440, 900], LIVE_SCALE), [0., 0., 1440., 900.]);
    assert_eq!(points([-2200, 40, 1600, 900], 2.0), [-1100., 20., 800., 450.]);
}

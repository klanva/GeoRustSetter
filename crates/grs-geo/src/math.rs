//! WGS84 spherical geometry, coordinate conversion, distance, bearing, and interpolation utilities.

/// Mean WGS84 Earth radius in meters (IUGG).
pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// Returns `true` if `(lat, lon)` are finite and within valid WGS84 bounds (`[-90, 90]` x `[-180, 180]`).
#[inline]
pub fn validate_lat_lon(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

/// Converts geographic `(lat, lon)` in degrees to a 3D unit-sphere ECEF vector `[x, y, z]`.
///
/// Indexing unit-sphere ECEF vectors in a 3D KD-tree avoids all polar and antimeridian
/// distortion because squared Euclidean distance is strictly monotonic with great-circle distance.
#[inline]
pub fn lat_lon_to_ecef(lat_deg: f64, lon_deg: f64) -> [f64; 3] {
    let lat = lat_deg.to_radians();
    let lon = lon_deg.to_radians();
    let cos_lat = lat.cos();
    [cos_lat * lon.cos(), cos_lat * lon.sin(), lat.sin()]
}

/// Converts a 3D unit (or non-zero) ECEF vector `[x, y, z]` back to geographic `(lat_deg, lon_deg)`.
#[inline]
pub fn ecef_to_lat_lon(v: [f64; 3]) -> (f64, f64) {
    let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if norm == 0.0 {
        return (0.0, 0.0);
    }
    let x = v[0] / norm;
    let y = v[1] / norm;
    let z = (v[2] / norm).clamp(-1.0, 1.0);
    let lat = z.asin().to_degrees();
    let lon = y.atan2(x).to_degrees();
    (lat, lon)
}

/// Converts squared Euclidean chord distance on the unit sphere to great-circle distance in kilometers.
#[inline]
pub fn ecef_sq_dist_to_km(sq_dist: f64) -> f64 {
    let chord = sq_dist.max(0.0).sqrt();
    let central_angle = 2.0 * (chord * 0.5).clamp(0.0, 1.0).asin();
    central_angle * (EARTH_RADIUS_M * 0.001)
}

/// Computes the Haversine great-circle distance in meters between two WGS84 coordinates.
#[inline]
pub fn haversine_distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let rlat1 = lat1.to_radians();
    let rlat2 = lat2.to_radians();

    let sin_dlat = (dlat * 0.5).sin();
    let sin_dlon = (dlon * 0.5).sin();
    let a = sin_dlat * sin_dlat + rlat1.cos() * rlat2.cos() * sin_dlon * sin_dlon;
    let c = 2.0 * a.clamp(0.0, 1.0).sqrt().asin();
    EARTH_RADIUS_M * c
}

/// Computes the initial forward azimuth (bearing) from `(lat1, lon1)` to `(lat2, lon2)`
/// in degrees clockwise from True North, normalized to `[0.0, 360.0)`.
#[inline]
pub fn initial_bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let rlat1 = lat1.to_radians();
    let rlat2 = lat2.to_radians();
    let dlon = (lon2 - lon1).to_radians();

    let y = dlon.sin() * rlat2.cos();
    let x = rlat1.cos() * rlat2.sin() - rlat1.sin() * rlat2.cos() * dlon.cos();
    let deg = y.atan2(x).to_degrees();
    (deg + 360.0) % 360.0
}

/// Normalizes a longitude in degrees into `[-180.0, 180.0]`.
#[inline]
pub fn normalize_lon(lon: f64) -> f64 {
    let mut l = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if l == -180.0 && lon > 0.0 {
        l = 180.0;
    }
    l
}

/// Linearly interpolates between two nearby coordinates, taking the shortest path across the antimeridian.
#[inline]
pub fn linear_interp_lat_lon(lat1: f64, lon1: f64, lat2: f64, lon2: f64, t: f64) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    let lat = lat1 + (lat2 - lat1) * t;
    let mut dlon = lon2 - lon1;
    if dlon > 180.0 {
        dlon -= 360.0;
    } else if dlon < -180.0 {
        dlon += 360.0;
    }
    let lon = normalize_lon(lon1 + dlon * t);
    (lat, lon)
}

/// Spherical linear interpolation (3D unit-vector SLERP) between two WGS84 coordinates.
///
/// Exact along the great-circle arc for arbitrarily long spans and polar/antimeridian crossings.
pub fn slerp_lat_lon(lat1: f64, lon1: f64, lat2: f64, lon2: f64, t: f64) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    if t == 0.0 {
        return (lat1, lon1);
    }
    if t == 1.0 {
        return (lat2, lon2);
    }
    let a = lat_lon_to_ecef(lat1, lon1);
    let b = lat_lon_to_ecef(lat2, lon2);
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
    let omega = dot.acos();

    if omega < 1e-7 {
        // Points are nearly coincident; linear blend on unit sphere avoids 0/0.
        let v = [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ];
        return ecef_to_lat_lon(v);
    }
    if (std::f64::consts::PI - omega).abs() < 1e-7 {
        // Antipodal points: fall back to linear interpolation.
        return linear_interp_lat_lon(lat1, lon1, lat2, lon2, t);
    }

    let sin_omega = omega.sin();
    let wa = ((1.0 - t) * omega).sin() / sin_omega;
    let wb = (t * omega).sin() / sin_omega;
    let v = [
        wa * a[0] + wb * b[0],
        wa * a[1] + wb * b[1],
        wa * a[2] + wb * b[2],
    ];
    ecef_to_lat_lon(v)
}

/// Fast perpendicular distance in meters from point `p` to segment `a -> b`
/// using local equirectangular tangent-plane projection (ideal for Douglas-Peucker simplification).
#[inline]
pub fn point_to_segment_distance_m(
    p_lat: f64,
    p_lon: f64,
    a_lat: f64,
    a_lon: f64,
    b_lat: f64,
    b_lon: f64,
) -> f64 {
    let mean_lat_rad = (0.5 * (a_lat + b_lat)).to_radians();
    let cos_lat = mean_lat_rad.cos();
    let rad_per_deg = std::f64::consts::PI / 180.0;

    let ax = a_lon * rad_per_deg * cos_lat * EARTH_RADIUS_M;
    let ay = a_lat * rad_per_deg * EARTH_RADIUS_M;
    let bx = b_lon * rad_per_deg * cos_lat * EARTH_RADIUS_M;
    let by = b_lat * rad_per_deg * EARTH_RADIUS_M;
    let px = p_lon * rad_per_deg * cos_lat * EARTH_RADIUS_M;
    let py = p_lat * rad_per_deg * EARTH_RADIUS_M;

    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }

    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = ax + t * dx;
    let proj_y = ay + t * dy;
    ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt()
}

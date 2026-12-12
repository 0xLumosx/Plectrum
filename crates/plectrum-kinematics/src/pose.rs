type Vector = [f64; 3];

/// Maps local coordinates into the base frame. Rotation is row-major.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub position_m: Vector,
    pub rotation: [Vector; 3],
}

impl Pose {
    pub const IDENTITY: Self = Self {
        position_m: [0.; 3],
        rotation: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };

    pub(crate) fn origin(position_m: Vector, [r, p, y]: Vector) -> Self {
        let (sr, cr) = r.sin_cos();
        let (sp, cp) = p.sin_cos();
        let (sy, cy) = y.sin_cos();
        // Fixed-axis xyz, i.e. Rz(yaw) Ry(pitch) Rx(roll).
        Self {
            position_m,
            rotation: [
                [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
                [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
                [-sp, cp * sr, cp * cr],
            ],
        }
    }

    pub(crate) fn rotate([x, y, z]: Vector, angle: f64) -> Self {
        let (s, c) = angle.sin_cos();
        let v = 1. - c;
        Self {
            rotation: [
                [x * x * v + c, x * y * v - z * s, x * z * v + y * s],
                [y * x * v + z * s, y * y * v + c, y * z * v - x * s],
                [z * x * v - y * s, z * y * v + x * s, z * z * v + c],
            ],
            ..Self::IDENTITY
        }
    }

    pub(crate) fn then(self, local: Self) -> Self {
        let r = local.rotation;
        let [x, y, z] = local.position_m;
        let offset = self.rotation.map(|[a, b, c]| a * x + b * y + c * z);
        Self {
            position_m: std::array::from_fn(|i| self.position_m[i] + offset[i]),
            rotation: self
                .rotation
                .map(|[a, b, c]| std::array::from_fn(|j| a * r[0][j] + b * r[1][j] + c * r[2][j])),
        }
    }
}

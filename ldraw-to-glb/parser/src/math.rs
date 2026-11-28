use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);

    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Vec3 { x, y, z }
    }

    pub fn dot(self, o: Vec3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    /// Unit vector, or zero if the vector has no length.
    pub fn normalized(self) -> Vec3 {
        let len = self.length();
        if len > 0.0 {
            self * (1.0 / len)
        } else {
            Vec3::ZERO
        }
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f64> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f64) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}

/// Affine transform as LDraw writes it on a type 1 line:
/// a row-major 3x3 linear part and a translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub m: [f64; 9],
    pub t: Vec3,
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        t: Vec3::ZERO,
    };

    pub fn apply(&self, p: Vec3) -> Vec3 {
        let m = &self.m;
        Vec3::new(
            m[0] * p.x + m[1] * p.y + m[2] * p.z + self.t.x,
            m[3] * p.x + m[4] * p.y + m[5] * p.z + self.t.y,
            m[6] * p.x + m[7] * p.y + m[8] * p.z + self.t.z,
        )
    }

    /// `self.then_inner(child)` applies `child` first, then `self`.
    pub fn compose(&self, child: &Transform) -> Transform {
        let a = &self.m;
        let b = &child.m;
        let mut m = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 3 + c] = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
            }
        }
        Transform { m, t: self.apply(child.t) }
    }

    pub fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
            + m[2] * (m[3] * m[7] - m[4] * m[6])
    }

    pub fn is_identity(&self) -> bool {
        *self == Transform::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_applies_child_first() {
        let translate = Transform { t: Vec3::new(10.0, 0.0, 0.0), ..Transform::IDENTITY };
        let scale = Transform { m: [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0], t: Vec3::ZERO };
        let p = Vec3::new(1.0, 1.0, 1.0);
        assert_eq!(scale.compose(&translate).apply(p), Vec3::new(22.0, 2.0, 2.0));
        assert_eq!(translate.compose(&scale).apply(p), Vec3::new(12.0, 2.0, 2.0));
    }

    #[test]
    fn mirror_has_negative_determinant() {
        let mirror = Transform { m: [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        assert!(mirror.determinant() < 0.0);
        assert!(Transform::IDENTITY.determinant() > 0.0);
    }
}

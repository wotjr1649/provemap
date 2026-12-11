use crate::errors::ShapeError;
use crate::util::double;

pub struct Circle {
    pub radius: f64,
}

impl Circle {
    pub fn unit() -> Circle {
        Circle { radius: 1.0 }
    }

    pub fn diameter(&self) -> f64 {
        double(self.radius)
    }

    pub fn checked(r: f64) -> Result<Circle, ShapeError> {
        if r < 0.0 {
            Err(ShapeError::Negative)
        } else {
            Ok(Circle { radius: r })
        }
    }
}

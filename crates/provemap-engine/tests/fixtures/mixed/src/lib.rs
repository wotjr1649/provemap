//! A small shapes crate.
pub mod aliasuse;
pub mod circle;
pub mod empty;
pub mod errors;
pub mod inner;
pub mod legacy;
pub mod model;
pub mod reexp;
pub mod util;

mod hidden;

pub use circle::Circle;
use crate::util::double;

pub trait Area {
    fn area(&self) -> f64;
}

pub struct Square {
    pub side: f64,
    label: String,
}

impl Area for Square {
    fn area(&self) -> f64 {
        self.side * self.side
    }
}

impl Square {
    pub fn new(side: f64) -> Square {
        let label = String::new();
        Square { side, label }
    }

    pub fn grow(&self) -> f64 {
        double(self.side)
    }
}

macro_rules! twice {
    ($e:expr) => {
        $e + $e
    };
}

pub fn total(shapes: &[Square]) -> f64 {
    let mut sum = 0.0;
    for s in shapes {
        sum += s.area();
    }
    sum + twice!(1.0)
}

pub fn peek(s: &Square) -> f64 {
    let n = s.missing;
    let _ = undefined_macro!(1);
    n + s.vanish()
}

pub fn make() -> Circle {
    util::later();
    empty::nothing();
    reexp::deep();
    Circle::unit()
}

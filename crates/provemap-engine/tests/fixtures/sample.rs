mod shapes {
    pub trait Area {
        fn area(&self) -> f64;
    }

    pub struct Square(pub f64);

    impl Area for Square {
        fn area(&self) -> f64 {
            self.0 * self.0
        }
    }
}

use shapes::{Area as _, Square};

fn main() {
    let side: Square = shapes::Square(2.0);
    println!("{}", side.area());
}

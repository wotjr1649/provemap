use serde::Serialize;

pub type Foo = u8;

pub enum Color {
    Red,
}

pub struct Point {
    pub name: u8,
}

impl Point {
    pub fn get(&self) -> u8 {
        self.name
    }
}

pub fn paint(c: Color, f: Foo) -> u8 {
    let _ = c;
    f
}

pub fn probe(x: Unknown) -> u8 {
    x.get() + x.name
}

pub struct Point {
    pub name: u8,
}

impl Point {
    pub fn get(&self) -> u8 {
        self.name
    }
}

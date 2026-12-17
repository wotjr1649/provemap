pub enum ShapeError {
    Negative,
    Nan,
}

impl ShapeError {
    pub fn describe(&self) -> &'static str {
        match self {
            ShapeError::Negative => "negative",
            ShapeError::Nan => "nan",
        }
    }
}

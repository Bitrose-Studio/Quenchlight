pub struct Greeter {
    pub count: i32,
}

impl Greeter {
    pub fn greet(&self, times: i32) -> i32 {
        self.count * times
    }
}

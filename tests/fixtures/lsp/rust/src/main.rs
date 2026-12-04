mod greeter;

use greeter::Greeter;

fn main() {
    let greeter = Greeter { count: 1 };
    let total = greeter.greet(2);
    println!("{}", totl);
}

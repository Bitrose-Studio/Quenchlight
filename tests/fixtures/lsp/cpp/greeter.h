#pragma once

struct Greeter {
    int count = 1;
    int greet(int times) const;
};

inline int Greeter::greet(int times) const {
    return count * times;
}

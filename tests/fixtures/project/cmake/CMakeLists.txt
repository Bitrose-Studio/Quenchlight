cmake_minimum_required(VERSION 3.20)
project(Fixture LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)

add_library(greeter STATIC src/greeter.cpp)
target_include_directories(greeter PUBLIC src)

add_executable(fixture_app src/main.cpp)
target_link_libraries(fixture_app PRIVATE greeter)

add_executable(greeter_test tests/greeter_test.cpp)
target_link_libraries(greeter_test PRIVATE greeter)

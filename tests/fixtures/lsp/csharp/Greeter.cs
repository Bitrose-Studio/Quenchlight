namespace Fixture;

public sealed class Greeter
{
    public int Count { get; set; } = 1;

    public int Greet(int times) => Count * times;
}

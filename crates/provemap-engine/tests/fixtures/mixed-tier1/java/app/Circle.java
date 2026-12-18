package app;

public class Circle extends Base implements Shape {
    public int area() {
        return areaOf(this);
    }

    public String describe() {
        return Util.helper(this.area());
    }

    static class Inner {
        void go() {
            helper(1);
        }
    }
}

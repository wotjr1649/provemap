package app;

public class Main {
    public static void main(String[] args) {
        Circle c = new Circle();
        c.area();
        System.out.println("ok");
        new Circle().describe();
        run();
    }

    static void run() {}
}

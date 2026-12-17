from app.shapes import Circle, helper as h

def run():
    c = Circle()
    c.area()
    h(1)
    getattr(c, "area")()
    print("ok")

@trace
def traced():
    run()

run()

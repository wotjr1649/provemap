MAX_SIDES = 12

class Shape:
    def area(self):
        return 0

    def describe(self):
        return helper(self.area())

class Circle(Shape):
    def area(self):
        return area_of(self)

def helper(x):
    def inner(y):
        return y
    return inner(x)

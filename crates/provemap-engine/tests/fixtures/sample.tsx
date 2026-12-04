import { Square } from "./sample";

export function Badge({ side }: { side: number }) {
  const shape = new Square(side);
  return <span title="넓이">{shape.area()}</span>;
}

export const App = () => <Badge side={2} />;

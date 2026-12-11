import { Button } from "./Button";
import { run } from "../index";

export function App() {
  return (
    <div>
      <Button label={run(1)} />
      <Missing />
    </div>
  );
}

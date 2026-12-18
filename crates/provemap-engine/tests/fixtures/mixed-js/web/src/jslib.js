export function helper() {
  return tsLike();
}

function tsLike() {
  return 1;
}

export class Widget {
  render() {
    return helper();
  }
}

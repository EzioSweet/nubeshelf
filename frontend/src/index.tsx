import { render } from "solid-js/web";

import { App } from "./App";
import "./styles/theme.scss";

const root = document.getElementById("app");
if (!root) {
  throw new Error("缺少挂载点 #app");
}

render(() => <App />, root);

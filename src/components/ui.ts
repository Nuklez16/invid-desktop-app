export function button(label: string, style = "secondary"): HTMLButtonElement {
  const control = document.createElement("button");
  control.type = "button";
  control.className = `button button--${style}`;
  control.textContent = label;
  return control;
}

export function loading(label: string): HTMLElement {
  const status = document.createElement("div");
  status.className = "loading";
  status.setAttribute("role", "status");
  const spinner = document.createElement("span");
  spinner.className = "spinner";
  spinner.setAttribute("aria-hidden", "true");
  status.append(spinner, label);
  return status;
}

export function state(title: string, description: string, action?: HTMLButtonElement): HTMLElement {
  const box = document.createElement("div");
  box.className = "empty-state";
  const heading = document.createElement("h3");
  heading.textContent = title;
  const detail = document.createElement("p");
  detail.textContent = description;
  box.append(heading, detail);
  if (action) box.append(action);
  return box;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Something went wrong. Try again.";
}

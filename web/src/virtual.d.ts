// CSV files imported as text (`with { type: "text" }`), such as the sample datasets.
declare module "*.csv" {
  const text: string;
  export default text;
}
// The module build.ts generates: one lazy import per figure in src/figures/.
declare module "virtual:figures" {
  export const figures: Record<string, () => Promise<{ default: (el: HTMLElement) => void | Promise<void> }>>;
}

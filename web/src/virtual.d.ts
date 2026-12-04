// The module build.ts generates: one lazy import per figure in src/figures/.
declare module "virtual:figures" {
  export const figures: Record<string, () => Promise<{ default: (el: HTMLElement) => void | Promise<void> }>>;
}

import "./styles.css";
import { createBackend } from "./backend";
import { wants3D } from "./gfx";
import { createPlain } from "./plain/plain";
import { createUI } from "./ui/ui";
import { createWagons } from "./wagons";

interface View {
  update(): void;
  step(dt: number): void;
  draw(): void;
  dispose(): void;
}

async function start() {
  const { backend, system } = await createBackend();
  const wagons = createWagons();
  const ui = createUI(backend, wagons, system);
  const stage = document.querySelector<HTMLElement>("#stage")!;
  wagons.couple(backend.snapshot());

  const plain = (): View => {
    document.body.dataset.view = "plain";
    const v = createPlain(stage, backend);
    v.update();
    return v;
  };
  let view: View | undefined;
  if (wants3D()) {
    try {
      // three.js is only loaded where it will be used
      const { createScene } = await import("./train/scene");
      const scene = createScene(stage, backend, wagons, ui);
      scene.canvas.addEventListener("webglcontextlost", () => {
        view?.dispose();
        view = plain();
      });
      view = scene;
      document.body.dataset.view = "3d";
    } catch (e) {
      console.warn("3D is not available", e);
      stage.replaceChildren();
    }
  }
  view ??= plain();

  let changed = true;
  backend.subscribe(() => (changed = true));
  let last = performance.now();
  const loop = (now: number) => {
    requestAnimationFrame(loop);
    const dt = Math.min(0.05, Math.max(0, now - last) / 1000);
    last = now;
    if (document.hidden) return;
    if (changed) {
      changed = false;
      wagons.couple(backend.snapshot());
      view!.update();
      ui.update();
    }
    ui.frame(dt);
    view!.step(dt);
    view!.draw();
  };
  requestAnimationFrame(loop);
}

void start();

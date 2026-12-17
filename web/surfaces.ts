// The window's surfaces and their ids (host.ts create_surface; deusex-web issue 1916).
//
// The worker waits for create_surface's answer (a synchronous call), and WebGL's setup
// (verifyWebGL's test context, the window's context, the scaler) takes up to 150 ms in WebKit: a
// DOS program's sound, made on the worker, ran dry meanwhile (Duke's dropout at its first frame).
// So the answer goes first and the presenter is made after it (a microtask: before the worker's
// next call is handled), with the surfaces asked for meanwhile.
//
// Every id comes from one counter here, whichever holds the surface (the presenter or a 2D
// canvas): a presenter made late (its first setup failed, a later create_surface tried again)
// makes its surfaces with the ids the program was given, not its own count from 1, which left the
// program drawing to a surface the presenter didn't have (a black screen; review of 1916).

/** What Surfaces needs of the presenter (present.ts Presenter). */
export interface SurfacePresenter {
  createSurface(width: number, height: number, id?: number): number;
  freeSurface(id: number): void;
}

/** A set_indexed the program doesn't wait for (host/src/wasm.rs post_indexed: a fifth argument
 * 1): it has an answer slot, but holding it (a pause) doesn't stop the program. */
export function isPostedFrame(data: { func?: string; args?: unknown[] }): boolean {
  return data.func === "set_indexed" && data.args?.[4] === 1;
}

export class Surfaces<P extends SurfacePresenter, C> {
  /** Draws the frames with WebGL (made by `makePresenter`), or undefined: `canvases` hold them. */
  presenter: P | undefined;
  /** Surfaces without a presenter (no WebGL 2, or ?2d), by id. */
  readonly canvases = new Map<number, C>();
  private next = 1;
  /** Surfaces asked for while the presenter is being made: id, width, height. */
  private due: [number, number, number][] | undefined;

  constructor(
    private makePresenter: () => P | undefined,
    private makeCanvas: (width: number, height: number) => C,
    private started: (presenter: P | undefined) => void = () => {},
  ) {}

  /** A new surface's id, answered at once. `wantPresenter`: draw it with WebGL if it can be
   * had (the first such surface starts the presenter after the answer). */
  create(width: number, height: number, wantPresenter: boolean): number {
    if (!this.presenter && !this.due && wantPresenter) {
      this.due = [];
      queueMicrotask(() => this.start());
    }
    const id = this.next++;
    if (this.due) this.due.push([id, width, height]);
    else if (this.presenter) this.presenter.createSurface(width, height, id);
    else this.canvases.set(id, this.makeCanvas(width, height));
    return id;
  }

  /** The program released surface `id` (deusex-web issue 1792). */
  free(id: number) {
    if (this.due) this.due = this.due.filter(([d]) => d !== id);
    if (this.canvases.delete(id)) return;
    this.presenter?.freeSurface(id);
  }

  /** Make the presenter, and the surfaces asked for meanwhile with the ids they were given. */
  private start() {
    const due = this.due ?? [];
    this.due = undefined;
    this.presenter = this.makePresenter();
    this.started(this.presenter);
    for (const [id, width, height] of due) {
      if (this.presenter) this.presenter.createSurface(width, height, id);
      else this.canvases.set(id, this.makeCanvas(width, height));
    }
  }
}

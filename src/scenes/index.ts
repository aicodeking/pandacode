import { skyColorsAt } from '../sky-math';
import { sceneIndex } from './pick';
import { REST_IDLE_FPS, SMOOTH_IDLE_FPS, twinkleIdleFps, type Scene } from './types';

/** A scene without its shader: everything the host needs before WebGL wakes (the per-thread pick, the CSS gradient
 * fallback, the idle rate). Synchronous and small, so `sceneFor()` and the fallback never wait. */
export type SceneMeta = Omit<Scene, 'fragment'>;

/** Each scene's metadata, eager (the `scene` objects in src/scenes/<id>.ts carry the same fields plus `fragment`). The
 * GLSL — tens of kilobytes across the scenes — stays in those modules, which load on demand (`loadFragment`): the sky
 * wakes WebGL for one scene at a time, so the bundle that boots the app carries none of it. In development a loaded
 * module whose fields differ from these is reported (`checkMeta`), and tests/scenes.spec.ts fails on that report. */
const METADATA: readonly SceneMeta[] = [
  { id: 'alpine', label: 'Alpine', idleFps: twinkleIdleFps, fallback: colors => [colors.top, colors.horizon, [.36, .5, .48]] },
  { id: 'aurora', label: 'Aurora', idleFps: () => SMOOTH_IDLE_FPS, fallback: () => [[.03, .06, .14], [.05, .16, .2], [.1, .32, .3]] },
  { id: 'dunes', label: 'Dunes', idleFps: twinkleIdleFps, fallback: colors => [colors.top, colors.horizon, [.86, .6, .42]] },
  { id: 'lagoon', label: 'Lagoon', idleFps: () => SMOOTH_IDLE_FPS, fallback: () => [[.35, .8, .85], [.08, .5, .6], [.3, .45, .45]] },
  { id: 'nebula', label: 'Nebula', idleFps: () => SMOOTH_IDLE_FPS, fallback: () => [[.06, .04, .16], [.22, .07, .26], [.05, .16, .2]] },
  { id: 'ocean', label: 'Ocean', idleFps: twinkleIdleFps, fallback: colors => [colors.top, colors.horizon, [.1, .36, .42]] },
  { id: 'rain', label: 'Rain', idleFps: () => REST_IDLE_FPS, fallback: colors => {
    const day = colors.top.reduce((sum, v) => sum + v, 0) > 1.2;
    return day ? [[.5, .58, .68], [.42, .5, .6], [.36, .42, .52]] : [[.05, .06, .12], [.1, .07, .14], [.2, .1, .12]];
  } },
  { id: 'sky', label: 'Sky', idleFps: twinkleIdleFps, fallback: colors => [colors.top, colors.mid, colors.horizon] },
];

/** The scene modules, each a lazy chunk (`./<id>.ts`); the helpers in this folder are not scenes. */
const LOADERS = import.meta.glob<Scene>(['./*.ts', '!./index.ts', '!./gl.ts', '!./pick.ts', '!./types.ts'], { import: 'scene' });

/** Sorted by id so the pick is stable. */
export const SCENES: readonly SceneMeta[] = [...METADATA].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
const SKY = SCENES.find(scene => scene.id === 'sky')!;

export const sceneById = (id: string | null | undefined): SceneMeta | undefined => SCENES.find(scene => scene.id === id);
/** The scene a thread always shows; no thread (the new-task page, the welcome) shows the sky. */
export const sceneFor = (threadId: string | null | undefined): SceneMeta => threadId ? SCENES[sceneIndex(threadId, SCENES.length)] : SKY;

/** Loaded shaders: the GLSL, or null when the module failed to load (the CSS fallback shows for good). */
const fragments = new Map<string, string | null>();
const loading = new Map<string, Promise<string | null>>();

/** A scene's fragment shader if its module has loaded (undefined: not yet, null: it failed). Never starts a load. */
export const fragmentOf = (id: string): string | null | undefined => fragments.get(id);

/** Loads a scene's module once (concurrent callers share the request) and resolves to its fragment shader, or null when
 * it cannot be loaded. */
export function loadFragment(id: string): Promise<string | null> {
  const known = fragments.get(id);
  if (known !== undefined) return Promise.resolve(known);
  const inflight = loading.get(id);
  if (inflight) return inflight;
  const load = LOADERS[`./${id}.ts`];
  const request = (load ? load() : Promise.reject(new Error('no such scene module')))
    .then(scene => {
      if (scene?.id !== id || typeof scene.fragment !== 'string') throw new Error('the module exports no matching scene');
      if (import.meta.env.DEV) checkMeta(scene);
      return scene.fragment;
    })
    .catch((error: unknown) => { console.warn(`Scene ${id}: shader failed to load`, error); return null; })
    .then(fragment => { fragments.set(id, fragment); loading.delete(id); return fragment; });
  loading.set(id, request);
  return request;
}

/** Development only: the eager metadata must say what the module says (label, idle rate, fallback at a few hours). */
function checkMeta(scene: Scene): void {
  const meta = sceneById(scene.id);
  const sample = (each: Pick<Scene, 'label' | 'fallback' | 'idleFps'>): string => JSON.stringify([each.label,
    [0, 1].map(night => each.idleFps?.(night) ?? null), [390, 720, 1120, 1380].map(minutes => each.fallback(skyColorsAt(minutes)))]);
  if (!meta || sample(meta) !== sample(scene)) console.warn(`Scene metadata for ${scene.id} differs from src/scenes/${scene.id}.ts: update src/scenes/index.ts`);
}

export type { Scene } from './types';

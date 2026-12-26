import { buildScene, type SceneInput } from './history-scene.ts';

self.onmessage = ({ data }: MessageEvent<SceneInput>) => {
  self.postMessage(buildScene(data));
};

import {useContext, useEffect, useRef, useState, type ReactNode} from 'react';
import {FilesLockedContext} from '../../shell/FilesLocked';
import type {FilesClient} from './client';

/** How long before an image that could not be shown just now is asked for again. */
export const IMAGE_AGAIN_MS = 2_000;
/** How often one that fails for no known reason is asked for again. */
const TRIES = 2;

/**
 * An image by its address on the app's own origin. While the phone's files
 * are locked there is none: the page drops it, and asks again after the
 * unlock. One that cannot be shown leaves `instead`, by the code that says why.
 */
export function FileImage({files, address, alt, onProblem, instead}: {
  files: FilesClient;
  address: string;
  alt: string;
  onProblem?: (code: string | null) => void;
  instead: (code: string) => ReactNode;
}) {
  const covered = useContext(FilesLockedContext);
  const [attempt, setAttempt] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  const tries = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  const shown = useRef('');
  const tell = useRef(onProblem);
  useEffect(() => { tell.current = onProblem; });
  useEffect(() => {
    shown.current = covered ? '' : address;
    tries.current = 0;
    setProblem(null);
    tell.current?.(null);
    return () => { shown.current = ''; window.clearTimeout(timer.current); };
  }, [address, covered]);

  const failed = async () => {
    const code = await files.problem(address);
    if (shown.current !== address) return;
    // Locked just now, or it opens after all: ask again before saying anything.
    if (code === 'storage.workspace_locked' || (tries.current < TRIES && (code === null || code === 'failed'))) {
      if (code !== 'storage.workspace_locked') tries.current += 1;
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setAttempt(value => value + 1), IMAGE_AGAIN_MS);
      return;
    }
    setProblem(code ?? 'failed');
    tell.current?.(code ?? 'failed');
  };
  if (problem) return <>{instead(problem)}</>;
  if (covered) return <span className="file-image file-image--none" />;
  return <img key={`${address}#${attempt}`} className="file-image" src={address} alt={alt} draggable={false} decoding="async" onError={() => void failed()} />;
}

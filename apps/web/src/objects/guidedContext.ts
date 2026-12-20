import {createContext, useContext} from 'react';
import {guidedCreateFor, type GuidedCreate} from './guided';

/** The guided creates the workspace's contributions serve this member (ADR 0046 §8). */
export const GuidedCreatesContext = createContext<readonly GuidedCreate[]>([]);

/** The guided create New offers for `object`, if the member is served one. */
export function useGuidedCreate(object: string | undefined): GuidedCreate | undefined {
  const guided = useContext(GuidedCreatesContext);
  return object ? guidedCreateFor(guided, object) : undefined;
}

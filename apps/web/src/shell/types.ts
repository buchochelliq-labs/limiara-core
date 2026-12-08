import type {DraftsContribution} from '../drafts/types';

export type Workspace = {id: string; name: string};

export type NavigationContribution = {
  id: string;
  label: string;
  route: string;
  icon?: string;
  order?: number;
};

export type SessionUser = {
  id: string;
  displayName: string;
  role: string;
};

export type ShellStatus = 'loading' | 'ready' | 'empty' | 'denied' | 'error';

/**
 * Why the shell shows no features, as a closed set: the shell words each
 * one from its catalogue in the member's language (ADR 0042 §3).
 */
export type ShellMessage = 'no-features' | 'no-workspaces' | 'denied' | 'load-failed' | 'revalidate-failed';

export type ShellViewModel = {
  status: ShellStatus;
  workspaces: Workspace[];
  activeWorkspaceId: string;
  navigation: NavigationContribution[];
  permissions: string[];
  activationRevision: string;
  user: SessionUser;
  message?: ShellMessage;
  /** Where this host keeps record drafts (ADR 0036 §3); absent when it keeps none. */
  drafts?: DraftsContribution | null;
  /** Whether the host takes route messages (ADR 0034 §9). */
  routeContext?: boolean;
};

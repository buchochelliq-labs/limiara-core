import type {ThemesContribution} from '../themes/contributions';
import type {DraftsContribution} from '../drafts/types';
import type {GuidedCreate} from '../objects/guided';

/** A workspace; on a device, `mode` says whether it is synced (`replica`) or kept only there (`local`). */
export type Workspace = {id: string; name: string; mode?: string};

export type NavigationContribution = {
  id: string;
  label: string;
  route: string;
  icon?: string;
  order?: number;
};

/** What an app item opens (ADR 0041 §6): an object (or one of its views), a saved report, or the reports page. */
export type AppItemKind = 'object' | 'report' | 'reports';

/** A view of an object an app item opens. */
export type AppItemView = 'list' | 'board' | 'calendar';

/** One item of an app, already resolved and filtered for the member by the host. */
export type AppItemContribution = {
  id: string;
  kind: AppItemKind;
  /** The object's plural label or the report's name, as the workspace has them now. */
  label: string;
  route: string;
  /** The object an object item opens, by API name. */
  object?: string;
  view?: AppItemView;
};

/** How the shell draws a dashboard card (ADR 0041 §5): host components only. */
export type AppCardPresentation = 'list' | 'count' | 'next' | 'report';

/**
 * One card of an app's Today home (ADR 0041 §5), as the host offers it to the
 * member: only cards the member may use, in the app's order. Every value is
 * inert text from the host.
 */
export type AppCardContribution = {
  /** `<plugin>:<name>`, what the card endpoint answers. */
  id: string;
  plugin: string;
  label: string;
  description?: string;
  presentation: AppCardPresentation;
  /** Where the card's heading links; `null` when the member cannot open its target. */
  route: string | null;
  /**
   * Set on a saved report the workspace added to the app (ADR 0041 §5), as
   * `@report:<report id>`, rather than a card the app's plugin declares.
   */
  workspace?: true;
  /**
   * Set on a widget the member made of their own (ADR 0048 §5), as
   * `@widget:<widget id>`, which only they see.
   */
  personal?: true;
  /**
   * `false` on a widget of the member's own whose query no longer plans for
   * them (an object or field they cannot read now): it shows "You don't
   * have access to this", so they can delete it (ADR 0048 §2).
   */
  available?: false;
};

/**
 * An app (ADR 0041 §6): named, ordered navigation with its own home. It grants
 * nothing; the host leaves out items the member cannot read, and apps with none.
 */
export type AppContribution = {
  id: string;
  label: string;
  description?: string;
  /** A token the shell maps to its own glyph; unknown tokens get the generic tile. */
  icon: string;
  items: AppItemContribution[];
  /** The cards of its Today home, in the app's order (ADR 0041 §5); absent or empty when it has none. */
  cards?: AppCardContribution[];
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
  /** The apps the member can use (ADR 0041 §6); empty or absent when the workspace's plugins declare none. */
  apps?: AppContribution[];
  /** The guided creates the member is served (ADR 0046 §8); empty or absent when none. */
  guidedCreates?: GuidedCreate[];
  /** The themes the workspace offers and its default (ADR 0047 §8); absent until the contributions load. */
  themes?: ThemesContribution;
  /** Whether the host takes route messages (ADR 0034 §9). */
  routeContext?: boolean;
  /** Whether the host holds the member's sync conflicts for review (ADR 0036 slice 2): a device replica only. */
  syncConflicts?: boolean;
};

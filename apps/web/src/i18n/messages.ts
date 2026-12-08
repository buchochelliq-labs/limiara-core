import type en from '../locales/en.json';

/** Every id in the source catalogue; an unknown id fails `pnpm typecheck`. */
export type MessageId = keyof typeof en;

declare global {
  namespace FormatjsIntl {
    interface Message {
      ids: MessageId;
    }
  }
}

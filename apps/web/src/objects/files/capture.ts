import type {FieldType} from '../api';

/**
 * Whether this build shows photos and signatures (ADR 0055, slice 3): the
 * development server, the tests and a build made with
 * `pnpm build:development`, never a release build. The constant is known
 * when the build is made, so a release holds none of the screens it guards;
 * `scripts/check-ios-release-build.sh` looks for them.
 */
export const captureScreens = import.meta.env.MODE !== 'production';

/** The field types that hold files, which the Object Manager offers in such a build only. */
export const fileFieldTypes: readonly {value: FieldType; label: string}[] = captureScreens
  ? [{value: 'photos', label: 'Photos'}, {value: 'signature', label: 'Signature'}]
  : [];

/** Whether a field holds files: shown in sections of their own, never among a record's details. */
export function holdsFiles(type: FieldType): boolean {
  return type === 'photos' || type === 'signature';
}

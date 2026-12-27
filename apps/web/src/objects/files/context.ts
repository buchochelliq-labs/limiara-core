import {createContext} from 'react';
import type {FilesClient} from './client';

/** The open workspace's files, or null where it keeps none: only one kept on this device does (ADR 0055 §11). */
export const FilesContext = createContext<FilesClient | null>(null);

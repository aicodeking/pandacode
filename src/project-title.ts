import type { Project } from './types';

/** The longest custom project name the native command accepts (storage::MAX_PROJECT_DISPLAY_NAME). */
export const MAX_PROJECT_DISPLAY_NAME = 80;

/** A project's user-facing title: its custom display name when set, else the folder name. */
export function projectTitle(project: Pick<Project, 'name' | 'displayName'> | null | undefined): string {
  return project ? project.displayName ?? project.name : '';
}

/** Trims a typed project name; empty clears it. Matches the native command's validation. */
export function normalizeProjectDisplayName(raw: string): string | null {
  const name = raw.trim();
  if (!name) return null;
  if (/[\u0000-\u001f\u007f-\u009f]/.test(name)) throw new Error('A project name cannot contain control characters.');
  if ([...name].length > MAX_PROJECT_DISPLAY_NAME) throw new Error(`A project name can be at most ${MAX_PROJECT_DISPLAY_NAME} characters.`);
  return name;
}

import test from 'node:test';
import assert from 'node:assert/strict';
import { MAX_PROJECT_DISPLAY_NAME, normalizeProjectDisplayName, projectTitle } from '../src/project-title.ts';

test('projectTitle prefers the custom name and falls back to the folder name', () => {
  assert.equal(projectTitle({ name: 'Workbench', displayName: 'Workbench HQ' }), 'Workbench HQ');
  assert.equal(projectTitle({ name: 'Workbench', displayName: null }), 'Workbench');
  assert.equal(projectTitle({ name: 'Workbench' }), 'Workbench');
  assert.equal(projectTitle(undefined), '');
});

test('normalizeProjectDisplayName trims, clears and rejects control characters and overlong names', () => {
  assert.equal(normalizeProjectDisplayName('  Workbench HQ  '), 'Workbench HQ');
  assert.equal(normalizeProjectDisplayName('   '), null);
  assert.equal(normalizeProjectDisplayName(''), null);
  assert.throws(() => normalizeProjectDisplayName('Work\nbench'), /control characters/);
  assert.throws(() => normalizeProjectDisplayName('Work\u0007bench'), /control characters/);
  const longest = 'x'.repeat(MAX_PROJECT_DISPLAY_NAME);
  assert.equal(normalizeProjectDisplayName(longest), longest);
  assert.throws(() => normalizeProjectDisplayName(longest + 'x'), /at most 80 characters/);
  // The limit counts code points, like Rust's `chars().count()`.
  assert.equal([...normalizeProjectDisplayName('😀'.repeat(MAX_PROJECT_DISPLAY_NAME))].length, MAX_PROJECT_DISPLAY_NAME);
});

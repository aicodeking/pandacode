import test from 'node:test';
import assert from 'node:assert/strict';
import { MAX_PROJECT_DISPLAY_NAME, defaultFolderAlias, normalizeProjectDisplayName, projectRoots, projectTitle, workspaceRootKey } from '../src/project-title.ts';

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

test('defaultFolderAlias, projectRoots, and workspaceRootKey match Rust rules on Windows paths and 48-char collisions', () => {
  assert.equal(defaultFolderAlias('C:/repo-a/sub'), 'sub');
  assert.equal(defaultFolderAlias('C:\\repo-a\\sub\\'), 'sub');
  assert.equal(workspaceRootKey('C:/Repo-A/Sub/'), 'c:\\repo-a\\sub');
  assert.equal(workspaceRootKey('C://Repo-A///Sub\\\\'), 'c:\\repo-a\\sub');
  assert.equal(workspaceRootKey('\\??\\C:\\Repo-A\\Sub\\'), 'c:\\repo-a\\sub');
  assert.equal(workspaceRootKey('\\??\\UNC\\Server\\Share\\Dir\\'), '\\\\server\\share\\dir');
  assert.equal(workspaceRootKey('/work//app///'), '/work/app');
  assert.equal(defaultFolderAlias('\\??\\C:\\repo-a\\sub\\'), 'sub');

  const longName = 'a'.repeat(48);
  const roots = projectRoots({
    path: `/work/${longName}`,
    additionalFolders: [{ path: `/other/${longName}` }],
  });
  assert.equal([...roots[0].alias].length, 48);
  assert.equal([...roots[1].alias].length, 48);
  assert.ok(roots[1].alias.endsWith('-2'));
});

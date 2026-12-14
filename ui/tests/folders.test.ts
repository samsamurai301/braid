import { describe, expect, it } from 'vitest';
import { byGroup, count, found, sample } from '../src/lib/folders.ts';
import type { FolderPreview, FoundRepo } from '../src/lib/types.ts';

const repo = (group: string, name: string): FoundRepo => ({ path: `${group}/${name}`, group, name });

function preview(repos: FoundRepo[]): FolderPreview {
  return { path: '/w/acme', display: '~/acme', name: 'acme', has_manifest: false, mapped: null, overlaps: null, repos };
}

describe('what the add-a-workspace screen says', () => {
  it('counts in words', () => {
    expect(count(1, 'repo')).toBe('1 repo');
    expect(count(3, 'repo')).toBe('3 repos');
    expect(count(0, 'repo')).toBe('0 repos');
  });

  it('groups repos in the order braidd found them', () => {
    const repos = [repo('apps', 'web'), repo('acme', 'api'), repo('apps', 'mobile')];
    expect(byGroup(repos)).toEqual([
      { group: 'apps', names: ['web', 'mobile'] },
      { group: 'acme', names: ['api'] },
    ]);
  });

  it('sums up what a folder holds', () => {
    expect(found(preview([]))).toBe('No git repos');
    expect(found(preview([repo('acme', 'api')]))).toBe('1 repo');
    expect(found(preview([repo('acme', 'api'), repo('acme', 'web')]))).toBe('2 repos');
    expect(found(preview([repo('apps', 'web'), repo('acme', 'api'), repo('apps', 'mobile')]))).toBe(
      '3 repos in 2 groups',
    );
  });

  it('names a few of a suggestion’s repos', () => {
    expect(sample(['api', 'web'], 2)).toBe('api, web');
    expect(sample(['api', 'web', 'sdk', 'docs', 'ios'], 9)).toBe('api, web, sdk, docs, ios and 4 more');
  });
});

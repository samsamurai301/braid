# Braid · Phase 6a — Git client audit

23 Dec 2026. `06-git-client.md` said on 18 Dec that every row of its parity matrix was built and tested. That was wrong. Two independent read-throughs traced every promise from git to a control a person can reach, and running the app showed layout faults no test measured. This file is the list of what was missing or wrong. A row is done when a person can do it in the UI, a test proves it, and it's ticked here with that test's name.

What the audit found sound: the graph and lanes, partial staging, discard with undo, commit options, merge and rebase basics, stashes, the text conflict resolver, blame with authorship, file and line history, statistics, Git Flow, custom commands with trust, LFS, PR list and create, and the ignore templates.

## A · Actions and safety

Faults first. A1 can lose work.

- [ ] **A1** Undo after a stopped rebase drops commits. A rebase, cherry-pick or revert that stops on a conflict records no undo entry, and "Continue" records its start from the detached HEAD in the middle, so undo can move the branch to the `onto` commit. Record the start when the operation begins, keep it through continue, skip and abort, and undo the whole operation in one step.
- [ ] **A2** Binary conflicts can't be resolved: the person is told to keep one side and gets no button.
- [ ] **A3** "Move other branches along" does nothing in an interactive rebase: Braid's own todo has no `update-ref` lines.
- [ ] **A4** "Review <branch> with <agent>" reviews the checked-out branch under the other branch's name.
- [ ] **A5** "Show in Finder" and "Open in terminal" always fail for a worktree.
- [ ] **A6** Line history runs at HEAD with line numbers from another revision, so it can show the wrong lines.
- [ ] **A7** Pushing a branch you're not on ignores its upstream and quietly retargets it.
- [ ] **A8** "Clean up branches" can delete some branches, fail on the rest, and record nothing to undo.
- [ ] **A9** Unstaging a rename leaves the old path's deletion staged.
- [ ] **A10** The external diff or merge tool holds the checkout's write lock until it is closed.
- [ ] **A11** Cancel in a dialog closes it while git keeps running.
- [ ] **A12** Smaller: the interactive rebase button is disabled for a valid plain rebase; the merge dialog offers squash with "never fast-forward", which git refuses; renaming a stash drops it before storing it again.
- [ ] **A13** Writes that record nothing to undo: stash push, apply, pop and rename, upstream changes, flow start and finish. Undo only offers the newest entry; show the history of what can be undone.

Missing:

- [ ] **A14** Rename a branch on its remote too. Delete a branch here and on its remote together.
- [ ] **A15** Pick many branches, tags or stashes in the sidebar and act on them together (delete, push, fast-forward, drop).
- [ ] **A16** Check out a remote branch as a worktree: the menu item is dead, and the lifecycle can't start from an existing branch.
- [ ] **A17** Rebase from the root.
- [ ] **A18** Keyboard equivalent of every drag: merge into, rebase onto and fast-forward another branch, with the source filled in.
- [ ] **A19** Conflict warning before a rebase, before several cherry-picks, and with the chosen mainline.
- [ ] **A20** Tag details: tagger, date, message and signature. Version sort puts `v1.0.0-rc1` before `v1.0.0`.
- [ ] **A21** Compare a stash with local changes. Stash and reapply around a checkout.
- [ ] **A22** Background fetch: opt-in, off by default, with an interval, for every repo of the workspace; and "Fetch all repos".
- [ ] **A23** Test a remote's connection from the UI (the route has no caller).
- [ ] **A24** Submodules: warn before pushing commits whose submodule commits aren't pushed; sync; open one as its own repo.
- [ ] **A25** The base column in the conflict resolver, from the index's base, not only when the file has diff3 markers.
- [ ] **A26** Pick several steps in the interactive rebase and act on them together.
- [ ] **A27** Bisect labels (good, bad, skipped) on the graph's rows.
- [ ] **A28** Clone from the person's GitHub or GitLab repos, through `gh` and `glab`; clone reachable from a button; "added to the workspace" only when it was; the running count includes clones.
- [ ] **A29** The git version is read at start; below the minimum, Braid says so in words.

## R · Reading and the working copy

Faults:

- [x] **R1** Every commit is marked "Not pushed yet" when the upstream's tip isn't among the loaded rows. (test: `the_log_says_exactly_which_commits_are_to_push_and_to_pull`)
- [x] **R2** A renamed file's diff shows it as wholly added: only the new path is asked for. (test: `a_renamed_file_diffs_against_its_old_path`)
- [x] **R3** A merge's details against its second parent list the first parent's files, and an unchanged file loads forever. (test: `a_merge_lists_its_files_against_the_parent_asked_for`; the empty diff: `says it is loading only until braidd answers`)
- [x] **R4** A file with only whitespace changes, with whitespace ignored, loads forever or says "Pick a file". (test: `says only whitespace changed, and offers to show it` in repo-view.test.ts)
- [x] **R5** Raw entries and patches are paired by position; pair them by path. (test: `patches_pair_with_files_by_path_not_by_position`, `a_changed_file_type_and_a_conflict_keep_their_own_patches`)
- [x] **R6** SVG diffs show a broken image and hide the text and line staging. (test: `shows an SVG as an image and as text with line staging`, `gives an SVG to <img> as inert data, bytes intact`; braidd still never serves one as a document: `svg_is_never_served_as_a_document`)
- [x] **R7** A single hunk over 5,000 lines (any big new file) is cut to nothing and reads "No changes". (test: `a_hunk_longer_than_the_limit_shows_its_start`)
- [x] **R8** "Create a repository" accepts `~/…` and the daemon refuses it. (test: `create_and_clone_take_a_path_from_home`)
- [x] **R9** Repo tabs show a stale branch, and only the active tab shows changes. Status for every repo of the workspace, kept fresh. (test: `every_repo_of_the_workspace_reports_its_branch_and_changes`, `read a repo again when braidd says it changed, once per burst`)
- [x] **R10** The activity list shows a fixed label instead of the command that ran, and leaves out init and worktree operations. (test: `activities_show_the_commands_that_ran`, `create_set_up_follow_park_and_remove`)
- [x] **R11** Palette entries for worktrees, the inbox and the fleet act on the hidden map from the Repository view. (test: `shows the map before acting on it`)

Missing:

- [x] **R12** Hide a branch, remote or tag from the graph; pick several refs to show; both remembered per repo. (test: `the_graph_leaves_out_hidden_refs_and_shows_only_picked_ones`, ui `refs in the graph`)
- [x] **R13** Stashes as rows in the graph. (test: `stashes_are_rows_in_the_graph_without_their_inner_commits`, ui `gives a stash in the graph its own actions and changes`)
- [x] **R14** Compare a branch, remote branch or tag with HEAD, and any commit or ref with the working tree. (test: `a_ref_compares_with_head_and_with_the_files_on_disk`, ui `comparing by name`)
- [x] **R15** A SHA in the search selects that commit in the full history and scrolls to it. (test: `a_sha_finds_its_commit_however_old`, ui `a SHA in the search`)
- [x] **R16** Columns that resize by drag and by key, and can be hidden; widths and the split are remembered. (test: ui `the commit list’s columns`)
- [x] **R17** The AI share of a commit in words and as a ribbon, not only a line count. (test: `a_commit_says_who_wrote_the_lines_it_adds`, ui `who wrote a commit`)
- [x] **R18** Show whitespace: marks for spaces, tabs and line endings. (test: ui `marks spaces, tabs and line ends over the text, on request`, `line_ends_survive_the_diff_and_line_staging`)
- [x] **R19** Sizes for binary files, before and after. (test: `binary_files_say_their_size_before_and_after`, ui `says how big a binary file was and is`)
- [x] **R20** Submodule diffs that list the commits between. (test: `a_submodule_move_lists_the_commits_between`, ui `lists the commits a submodule moves over`)
- [x] **R21** The editor is the person's choice: a setting, then `core.editor` or `$VISUAL` when it's a known graphical editor, then what's installed. (test: `the_editor_is_a_setting_then_what_git_uses`, `the_setting_wins_then_git_then_visual_then_what_is_here`, ui `choosing the editor`)
- [x] **R22** Copy or save a patch of a file, a range or local changes; apply a patch from a file or the clipboard, checked first. (test: `patches_carry_any_change_to_another_checkout`, `a_patch_is_copied_saved_checked_applied_and_undone`, ui `patches`)
- [x] **R23** `commit.template` fills an empty commit box. Recent messages come from the repo's history as well as this browser. (test: `the_commit_template_and_past_messages_help_to_write`, ui `the commit message`)
- [x] **R24** Ignore by a pattern the person types, showing what it would match. (test: `a_pattern_shows_what_it_would_ignore_first`, `merges_collapse_and_templates_add_through_the_routes`, ui `ignoring by a pattern`)
- [x] **R25** Stash the picked files; a right click keeps a multi-selection. (test: `stashing_picked_files_takes_those_and_nothing_else`, `picked_files_in_every_state_stash_and_come_back`, ui `picking several changed files`)
- [x] **R26** The palette in the Repository view finds commits and files as well, and has every git action. (test: `files_are_found_by_name_new_ones_too`, ui `finding things in the Repository view`)
- [x] **R27** Hunk buttons with names that tell hunks apart. (test: ui `gives every hunk’s buttons a name of their own`)
- [x] **R28** Open a commit, branch or compare on the map (Changes lens for that range), the first half of "review as a picture". Change stories stay in M4. (test: `a_commit_or_a_branch_shows_on_the_map`, ui `a commit on the map`)
- [ ] **R29** The budgets in `06-git-client.md` are measured on a 100,000-commit repo by a script, and CI fails when a smaller one gets slower.

## T · Tests

- [ ] **T1** Browser tests that write: stage a file, a hunk and a line; commit; amend; branch, merge with a conflict, resolve and continue; undo; stash; push to a local remote. In a throwaway workspace, in CI.
- [ ] **T2** Layout measured in the browser (`ui/e2e/layout.spec.ts`), and the screenshots looked at by a person.
- [ ] **T3** Every write route has a test against real git (rebase, cherry-pick, revert, tags, stash drop, bisect, submodules, fast-forward, upstream, reset file, remote edit, remove and test had none).

## Decided, not missing

- `n` and `N` move between hunks; `p` is push. The matrix row said `n`/`p`.
- Issue patterns live in `.braid/links.toml`, not `braid.toml`, because they belong to a repo, not a workspace.
- Content search uses `-S` (the number of occurrences changed), as Fork does.
- AI messages: Claude Code and Codex. Cursor arrives with Cursor capture.

# Braid · Phase 6a — Git client audit

23 Dec 2026. `06-git-client.md` said on 18 Dec that every row of its parity matrix was built and tested. That was wrong. Two independent read-throughs traced every promise from git to a control a person can reach, and running the app showed layout faults no test measured. This file is the list of what was missing or wrong. A row is done when a person can do it in the UI, a test proves it, and it's ticked here with that test's name.

What the audit found sound: the graph and lanes, partial staging, discard with undo, commit options, merge and rebase basics, stashes, the text conflict resolver, blame with authorship, file and line history, statistics, Git Flow, custom commands with trust, LFS, PR list and create, and the ignore templates.

## A · Actions and safety

Faults first. A1 can lose work.

- [x] **A1** Undo after a stopped rebase drops commits. A rebase, cherry-pick or revert that stops on a conflict records no undo entry, and "Continue" records its start from the detached HEAD in the middle, so undo can move the branch to the `onto` commit. Record the start when the operation begins, keep it through continue, skip and abort, and undo the whole operation in one step. (tests in `crates/braidd/tests/undo.rs`: `a_rebase_that_stops_on_its_first_commit_is_undone_whole`, `cherry_picks_and_reverts_that_stop_are_undone_whole`, `skipping_through_a_rebase_is_undone_whole_and_aborting_needs_no_undo`, `operations_shared_with_a_terminal_are_undone_right_or_not_offered`)
- [x] **A2** Binary conflicts can't be resolved: the person is told to keep one side and gets no button. (tests: `a_binary_conflict_keeps_either_side_or_goes`, `text_that_is_not_utf8_is_never_rewritten_line_by_line` in `crates/braidd/tests/writes.rs`; the buttons, "offers each side by its branch" in `ui/tests/repo-actions.test.ts`)
- [x] **A3** "Move other branches along" does nothing in an interactive rebase: Braid's own todo has no `update-ref` lines. (tests: `an_interactive_rebase_moves_other_branches_along` in `crates/braidd/tests/writes.rs`; what the dialog shows, "shows where each ends up, as braidd moves it" in `ui/tests/repo-actions.test.ts`)
- [x] **A4** "Review <branch> with <agent>" reviews the checked-out branch under the other branch's name. (test: `a_review_reads_the_branch_it_names` in `crates/braidd/tests/programs.rs`)
- [x] **A5** "Show in Finder" and "Open in terminal" always fail for a worktree. (test: `a_worktree_opens_in_the_file_manager_and_a_terminal` in `crates/braidd/tests/programs.rs`)
- [x] **A6** Line history runs at HEAD with line numbers from another revision, so it can show the wrong lines. (tests: `line_history_reads_the_lines_where_they_were_picked` in `crates/braidd/tests/writes.rs`; "are counted in the newer version, never mixed with the older" in `ui/tests/repo-actions.test.ts`)
- [x] **A7** Pushing a branch you're not on ignores its upstream and quietly retargets it. (test: "of a branch you’re not on goes to the branch it tracks" in `ui/tests/repo-menus.test.ts`)
- [x] **A8** "Clean up branches" can delete some branches, fail on the rest, and record nothing to undo. (tests: `branches_are_deleted_together_or_not_at_all` and `a_delete_git_does_only_in_part_says_so_and_can_be_undone` in `crates/braidd/tests/writes.rs`; "cleaning up deletes nothing until each unmerged one is decided" in `ui/tests/repo-menus.test.ts`)
- [x] **A9** Unstaging a rename leaves the old path's deletion staged. (test: `a_rename_is_unstaged_and_stashed_whole` in `crates/braidd/tests/writes.rs`)
- [x] **A10** The external diff or merge tool holds the checkout's write lock until it is closed. (test: `an_open_diff_or_merge_tool_holds_nothing_up` in `crates/braidd/tests/writes.rs`)
- [x] **A11** Cancel in a dialog closes it while git keeps running. (tests: `cancel_stops_git_and_leaves_no_lock_behind` in `crates/braidd/tests/writes.rs`; "is cancelled by its own ID, and says it was, not that it failed" in `ui/tests/repo-menus.test.ts`)
- [x] **A12** Smaller: the interactive rebase button is disabled for a valid plain rebase; the merge dialog offers squash with "never fast-forward", which git refuses; renaming a stash drops it before storing it again. (tests: `a_plain_rebase_onto_a_base_that_moved_is_offered`, `a_merge_does_what_its_choice_says` and `a_stash_survives_a_rename_that_fails_anywhere` in `crates/braidd/tests/writes.rs`; "is worth running as it is when the base moved" in `ui/tests/repo-rebase.test.ts`; "sends each choice as git takes it" in `ui/tests/repo-menus.test.ts`)
- [x] **A13** Writes that record nothing to undo: stash push, apply, pop and rename, upstream changes, flow start and finish. Undo only offers the newest entry; show the history of what can be undone. (tests: `a_stash_push_comes_back_as_it_was`, `applying_and_popping_a_stash_are_undone`, `a_stash_that_conflicts_is_undone_too`, `renaming_and_dropping_stashes_are_undone_in_place`, `a_stash_is_not_put_back_over_newer_work`, `changes_brought_in_without_a_commit_are_undone`, `what_a_branch_tracks_is_undone`, `git_flow_is_undone_step_by_step`, `a_flow_that_stops_on_conflicts_is_undone_once_it_is_aborted`, `older_actions_are_undone_too_when_nothing_moved_them`; UI: "shows them all when the newest can’t be")

Missing:

- [x] **A14** Rename a branch on its remote too. Delete a branch here and on its remote together. (tests: `a_branch_is_renamed_here_and_on_its_remote`, `a_rename_the_remote_refuses_changes_nothing`, `branches_go_here_and_on_their_remotes_together`, `deleting_both_copies_counts_what_only_they_have`, `nothing_goes_when_the_remote_moved_or_another_branch_tracks_it`; UI: "a branch and its copy on a remote")
- [x] **A15** Pick many branches, tags or stashes in the sidebar and act on them together (delete, push, fast-forward, drop). (tests: `several_branches_are_pushed_each_to_its_own_place`, `a_push_refused_for_one_branch_says_which_went`, `several_branches_fast_forward_together_or_not_at_all`, `tags_are_pushed_and_deleted_together`, `remote_branches_are_deleted_together_as_last_seen`, `stashes_are_dropped_only_when_they_are_still_the_ones_shown`; UI: "several rows of the sidebar")
- [x] **A16** Check out a remote branch as a worktree: the menu item is dead, and the lifecycle can't start from an existing branch. (tests: `a_remote_branch_gets_a_worktree_on_a_local_branch_that_tracks_it`, `a_branch_that_exists_is_checked_out_and_stays_when_the_worktree_goes`, `a_branch_that_exists_gets_a_worktree`, `an_existing_branch_is_checked_out_from_the_cli`; UI: "a worktree of a branch that exists")
- [x] **A17** Rebase from the root. (test: `a_rebase_can_start_from_the_first_commit`; UI: "asks for the commit it lands on, or the first commit when there is none", "edits from any commit on, the first one too")
- [x] **A18** Keyboard equivalent of every drag: merge into, rebase onto and fast-forward another branch, with the source filled in. (UI: "every drag, by key" (3 tests))
- [x] **A19** Conflict warning before a rebase, before several cherry-picks, and with the chosen mainline. (tests: `a_series_is_foreseen_as_git_replays_it` (each prediction checked against what git then does), `conflicts_are_foreseen_before_a_rebase_or_several_picks`; UI: "the conflict warning" (2 tests), "is foreseen in its own order, without the dropped commits")
- [x] **A20** Tag details: tagger, date, message and signature. Version sort puts `v1.0.0-rc1` before `v1.0.0`. (tests: `a_tag_says_who_made_it_and_whether_its_signature_holds`, `signatures_read_as_git_reads_them`, `tags_are_made_and_removed` (version order); UI: "opens its details", "keep braidd’s order: by version, a pre-release under its release")
- [x] **A21** Compare a stash with local changes. Stash and reapply around a checkout. (tests: `a_stash_is_compared_with_the_files_on_disk`, `local_changes_move_along_with_a_checkout_when_asked`, `changes_that_dont_fit_the_other_branch_are_never_lost`; UI: "a checkout with local changes in the way" (3 tests), "a stash’s menu")
- [x] **A22** Background fetch: opt-in, off by default, with an interval, for every repo of the workspace; and "Fetch all repos". (tests: `every_repo_is_fetched_at_once`, `fetching_every_repo_can_be_cancelled`, `nothing_is_fetched_in_the_background_unless_asked`, `the_background_makes_way_for_the_persons_own_fetch`, `the_background_never_asks_for_a_password`, `the_rest_of_the_file_stays_as_it_is`; UI: "fetching every repo", "fetching in the background")
- [x] **A23** Test a remote's connection from the UI (the route has no caller). (tests: `a_remote_is_tested_before_and_after_it_is_added`, `a_test_that_hangs_holds_nothing_up_and_can_be_cancelled`; UI: "testing a remote’s connection" (4 tests))
- [ ] **A24** Submodules: warn before pushing commits whose submodule commits aren't pushed; sync; open one as its own repo.
- [ ] **A25** The base column in the conflict resolver, from the index's base, not only when the file has diff3 markers.
- [ ] **A26** Pick several steps in the interactive rebase and act on them together.
- [ ] **A27** Bisect labels (good, bad, skipped) on the graph's rows.
- [ ] **A28** Clone from the person's GitHub or GitLab repos, through `gh` and `glab`; clone reachable from a button; "added to the workspace" only when it was; the running count includes clones.
- [ ] **A29** The git version is read at start; below the minimum, Braid says so in words.

## R · Reading and the working copy

Faults:

- [ ] **R1** Every commit is marked "Not pushed yet" when the upstream's tip isn't among the loaded rows.
- [ ] **R2** A renamed file's diff shows it as wholly added: only the new path is asked for.
- [ ] **R3** A merge's details against its second parent list the first parent's files, and an unchanged file loads forever.
- [ ] **R4** A file with only whitespace changes, with whitespace ignored, loads forever or says "Pick a file".
- [ ] **R5** Raw entries and patches are paired by position; pair them by path.
- [ ] **R6** SVG diffs show a broken image and hide the text and line staging.
- [ ] **R7** A single hunk over 5,000 lines (any big new file) is cut to nothing and reads "No changes".
- [ ] **R8** "Create a repository" accepts `~/…` and the daemon refuses it.
- [ ] **R9** Repo tabs show a stale branch, and only the active tab shows changes. Status for every repo of the workspace, kept fresh.
- [ ] **R10** The activity list shows a fixed label instead of the command that ran, and leaves out init and worktree operations.
- [ ] **R11** Palette entries for worktrees, the inbox and the fleet act on the hidden map from the Repository view.

Missing:

- [ ] **R12** Hide a branch, remote or tag from the graph; pick several refs to show; both remembered per repo.
- [ ] **R13** Stashes as rows in the graph.
- [ ] **R14** Compare a branch, remote branch or tag with HEAD, and any commit or ref with the working tree.
- [ ] **R15** A SHA in the search selects that commit in the full history and scrolls to it.
- [ ] **R16** Columns that resize by drag and by key, and can be hidden; widths and the split are remembered.
- [ ] **R17** The AI share of a commit in words and as a ribbon, not only a line count.
- [ ] **R18** Show whitespace: marks for spaces, tabs and line endings.
- [ ] **R19** Sizes for binary files, before and after.
- [ ] **R20** Submodule diffs that list the commits between.
- [ ] **R21** The editor is the person's choice: a setting, then `core.editor` or `$VISUAL` when it's a known graphical editor, then what's installed.
- [ ] **R22** Copy or save a patch of a file, a range or local changes; apply a patch from a file or the clipboard, checked first.
- [ ] **R23** `commit.template` fills an empty commit box. Recent messages come from the repo's history as well as this browser.
- [ ] **R24** Ignore by a pattern the person types, showing what it would match.
- [ ] **R25** Stash the picked files; a right click keeps a multi-selection.
- [ ] **R26** The palette in the Repository view finds commits and files as well, and has every git action.
- [ ] **R27** Hunk buttons with names that tell hunks apart.
- [ ] **R28** Open a commit, branch or compare on the map (Changes lens for that range), the first half of "review as a picture". Change stories stay in M4.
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

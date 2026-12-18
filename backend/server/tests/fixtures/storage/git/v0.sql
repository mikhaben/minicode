CREATE TABLE managed_worktrees (
    path TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    main TEXT NOT NULL,
    branch TEXT NOT NULL,
    identity TEXT NOT NULL,
    token TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE worktree_owners (
    token TEXT NOT NULL REFERENCES managed_worktrees(token) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    app TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (token, session_id)
) STRICT;

CREATE TRIGGER worktree_owner_insert AFTER INSERT ON sessions
WHEN json_valid(NEW.body)
BEGIN
    INSERT INTO worktree_owners (token, session_id, app)
    SELECT token, NEW.id, NEW.app FROM managed_worktrees
    WHERE path = coalesce(json_extract(NEW.body, '$.session.worktreeCwd'), json_extract(NEW.body, '$.session.cwd'))
      AND coalesce(json_extract(NEW.body, '$.session.worktreeRemoved'), 0) = 0
    ON CONFLICT (token, session_id) DO UPDATE SET deleted = 0;
END;

CREATE TRIGGER worktree_owner_update AFTER UPDATE ON sessions
WHEN json_valid(NEW.body)
BEGIN
    INSERT INTO worktree_owners (token, session_id, app)
    SELECT token, NEW.id, NEW.app FROM managed_worktrees
    WHERE path = coalesce(json_extract(NEW.body, '$.session.worktreeCwd'), json_extract(NEW.body, '$.session.cwd'))
      AND coalesce(json_extract(NEW.body, '$.session.worktreeRemoved'), 0) = 0
    ON CONFLICT (token, session_id) DO UPDATE SET deleted = 0;
    UPDATE managed_worktrees
    SET branch = json_extract(NEW.body, '$.session.branch')
    WHERE path = coalesce(json_extract(NEW.body, '$.session.worktreeCwd'), json_extract(NEW.body, '$.session.cwd'))
      AND json_extract(NEW.body, '$.session.branch') IS NOT NULL
      AND coalesce(json_extract(NEW.body, '$.session.worktreeRemoved'), 0) = 0
      AND json_extract(OLD.body, '$.autoWorktreeBranch') = branch;
END;

CREATE TRIGGER worktree_owner_delete BEFORE DELETE ON sessions
BEGIN
    UPDATE worktree_owners SET deleted = 1 WHERE session_id = OLD.id;
END;

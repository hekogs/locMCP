# Browser workflow
Choose an owned browser_session, page and frame. Use browser_snapshot or browser_find for fresh references. For a single document, browser_action_batch supports up to 20 steps. Use get to inspect a property and is with equals to assert a precondition. Mutations need distinct references. Use wait with a condition, then snapshot for new references.

Inspect stopped_at and completed when the batch stops. Never replay already delivered actions. Refresh references after navigation. Inspect dialogs before deciding how to handle them.

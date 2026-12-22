-- System area: favourites and recent items, per account and object.
-- Rows are removed with the account. The app is never stored: it is read from
-- the menu at request time, so a removed menu or app drops out of every list.
CREATE TABLE FW_NavigationItem (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES FW_Account(id) ON DELETE CASCADE,
    menu_name TEXT NOT NULL,
    item_id TEXT NOT NULL,
    favorite INTEGER NOT NULL DEFAULT 0 CHECK(favorite IN (0, 1)),
    last_opened_ms INTEGER CHECK(last_opened_ms IS NULL OR last_opened_ms >= 0),
    UNIQUE(account_id, menu_name, item_id)
) STRICT;

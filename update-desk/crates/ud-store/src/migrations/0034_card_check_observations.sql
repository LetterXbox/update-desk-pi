-- PLAN Task 27b (DESIGN 14.1 items 2 and 3): version-2 cards produce
-- observations. A checker run that saved its card to the catalog, and every
-- scheduled re-check, records its installed and upstream reads as
-- observations in the run's `checks` row (origin `card_check`), and names
-- them here. The Update form names these observations, and a click snapshot
-- refers to them.
--
-- The columns are set when the run is finished, in the same update that
-- records its result; `card_checks_finished_once` refuses any change
-- afterwards. A run that recorded none (a rejected card, a run before this
-- migration) keeps NULL.
ALTER TABLE card_checks ADD COLUMN installed_obs INTEGER REFERENCES observations(seq);
ALTER TABLE card_checks ADD COLUMN upstream_obs INTEGER REFERENCES observations(seq);

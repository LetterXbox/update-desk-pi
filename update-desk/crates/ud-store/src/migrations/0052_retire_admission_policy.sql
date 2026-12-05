-- PLAN Task 33 Batch 5 (DESIGN 15.2.4, 2.1 item 6): decision 76's opt-in
-- retires, so the host's admission policy revisions (0044) and each
-- snapshot item's frozen setting, wrapper mode and policy revision (0043,
-- 0044) go. The owner's click authorizes account work; nothing read them.
-- Snapshots stored before keep every other part and still load.
DROP TRIGGER IF EXISTS click_item_admission_no_update;
DROP TRIGGER IF EXISTS click_item_admission_no_delete;
DROP TABLE IF EXISTS click_item_admission;

DROP TRIGGER IF EXISTS click_item_policy_no_update;
DROP TRIGGER IF EXISTS click_item_policy_no_delete;
DROP TABLE IF EXISTS click_item_policy;

DROP TRIGGER IF EXISTS host_admission_policy_no_update;
DROP TRIGGER IF EXISTS host_admission_policy_no_delete;
DROP TABLE IF EXISTS host_admission_policy;

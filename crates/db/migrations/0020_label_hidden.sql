-- Phase 4 slice 3 (plan 021): labels hidden in Gmail's label list
-- (`labelListVisibility = labelHide`) stay out of the sidebar.
ALTER TABLE labels ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;

-- Speaker/emotion corrections must survive Vision reruns without preventing translation.
ALTER TABLE text_regions ADD COLUMN delivery_edited INTEGER NOT NULL DEFAULT 0 CHECK (delivery_edited IN (0, 1));

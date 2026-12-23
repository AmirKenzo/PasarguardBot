UPDATE bot_texts SET lang = 'fa' WHERE lang IS NULL OR lang = '';
ALTER TABLE bot_texts MODIFY COLUMN lang VARCHAR(10) NOT NULL DEFAULT 'fa';
CREATE UNIQUE INDEX uq_bot_texts_key_lang ON bot_texts (`key`, lang);

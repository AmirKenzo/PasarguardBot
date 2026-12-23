CREATE TABLE theme_packs (
    id INT NOT NULL AUTO_INCREMENT,
    name VARCHAR(100) NOT NULL,
    data LONGTEXT NOT NULL,
    source_bot VARCHAR(40),
    created_by BIGINT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE TABLE theme_pack_imports (
    id INT NOT NULL AUTO_INCREMENT,
    pack_id INT,
    actor_id BIGINT,
    pack_name VARCHAR(100),
    mode VARCHAR(10) NOT NULL DEFAULT 'merge',
    summary TEXT,
    backup LONGTEXT NOT NULL,
    created_at BIGINT NOT NULL,
    restored_at BIGINT,
    PRIMARY KEY (id)
);

CREATE INDEX ix_theme_pack_imports_created ON theme_pack_imports (created_at);

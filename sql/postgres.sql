-- Aplique uma vez no esquema da aplicação, usando o papel de migração.
CREATE TABLE arara_identities (
    issuer      VARCHAR(512) COLLATE "C" NOT NULL,
    subject_key VARCHAR(43)  COLLATE "C" NOT NULL,
    user_id     VARCHAR(43)  COLLATE "C" NOT NULL,
    CONSTRAINT arara_identity_pk PRIMARY KEY (issuer, subject_key),
    CONSTRAINT arara_identity_per_user UNIQUE (user_id, issuer),
    CONSTRAINT arara_identity_lengths CHECK (
        octet_length(issuer) BETWEEN 1 AND 512 AND
        octet_length(subject_key) = 43 AND
        octet_length(user_id) = 43
    )
);

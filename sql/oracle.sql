-- Aplique uma vez no esquema da aplicação. RAW preserva maiúsculas e minúsculas.
CREATE TABLE arara_identities (
    issuer      RAW(512) NOT NULL,
    subject_key RAW(43)  NOT NULL,
    user_id     RAW(43)  NOT NULL,
    CONSTRAINT arara_identity_pk PRIMARY KEY (issuer, subject_key),
    CONSTRAINT arara_identity_per_user UNIQUE (user_id, issuer),
    CONSTRAINT arara_identity_lengths CHECK (
        LENGTH(RAWTOHEX(subject_key)) = 86 AND
        LENGTH(RAWTOHEX(user_id)) = 86
    )
);

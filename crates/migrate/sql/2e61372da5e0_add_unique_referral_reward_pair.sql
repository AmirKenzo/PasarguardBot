-- MySQL cannot delete from a table it reads directly, hence the derived table.
DELETE FROM referral_rewards WHERE id NOT IN (
    SELECT keep_id FROM (
        SELECT MIN(id) AS keep_id FROM referral_rewards GROUP BY referrer_id, referred_id
    ) AS keep_rows
);
CREATE UNIQUE INDEX uq_refrewards_pair ON referral_rewards (referrer_id, referred_id);

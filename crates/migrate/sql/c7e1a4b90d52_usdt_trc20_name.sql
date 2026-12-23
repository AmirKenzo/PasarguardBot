UPDATE wallets SET type = 'USDT-TRC20' WHERE UPPER(TRIM(type)) = 'USDT';
UPDATE cryptopayments SET arz = 'USDT-TRC20' WHERE UPPER(TRIM(arz)) = 'USDT';

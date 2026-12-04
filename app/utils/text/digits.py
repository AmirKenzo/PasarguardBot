"""Digit normalization for user input typed on Persian or Arabic keyboards."""

_TO_ASCII_DIGITS = str.maketrans("۰۱۲۳۴۵۶۷۸۹٠١٢٣٤٥٦٧٨٩", "01234567890123456789")


def to_ascii_digits(text: str | None) -> str:
    """Return ``text`` with Persian (۰-۹) and Arabic-Indic (٠-٩) digits replaced by 0-9."""
    return (text or "").translate(_TO_ASCII_DIGITS)

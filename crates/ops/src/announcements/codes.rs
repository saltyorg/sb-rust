//! The stable code of each problem `sb announcements check` reports, as
//! the announcements contract (`schema/announcements.v1.md`, which
//! Saltbox publishes with its role metadata) lists them, and the
//! announcement-conditions spec's "`sb announcements check`, added
//! rules" assigns them. A code keeps its meaning in every version of
//! the contract, so these values never change; each constant is named
//! after the contract's name for its code.

/// The file isn't YAML Ansible's loader accepts.
pub const YAML_SYNTAX: &str = "ANN-F001";
/// A mapping has the same key twice.
pub const DUPLICATE_KEY: &str = "ANN-F002";
/// The file's root isn't a mapping.
pub const ROOT_NOT_MAPPING: &str = "ANN-F003";
/// A field of the wrong YAML type.
pub const FIELD_TYPE: &str = "ANN-F004";
/// The file can't be read: not UTF-8 text of at most 1 MiB.
pub const UNREADABLE: &str = "ANN-F005";
/// `schema:` is a version sb doesn't support.
pub const SCHEMA_UNSUPPORTED: &str = "ANN-F010";
/// `schema:` isn't a version number.
pub const SCHEMA_NOT_A_NUMBER: &str = "ANN-F011";

/// `date`, `title` or `message` is missing.
pub const FIELD_MISSING: &str = "ANN-E001";
/// `date` isn't a date as `YYYY-MM-DD`.
pub const DATE_FORMAT: &str = "ANN-E002";
/// An earlier entry has the same date and title.
pub const DUPLICATE_ENTRY: &str = "ANN-E003";
/// An entry key the contract doesn't define.
pub const UNKNOWN_KEY: &str = "ANN-E004";
/// `required_folder` or `required_file` has a value.
pub const LEGACY_KEY: &str = "ANN-E010";
/// `message` has HTML.
pub const MESSAGE_HTML: &str = "ANN-E020";
/// `message` links to a label it doesn't define.
pub const MESSAGE_UNDEFINED_LINK: &str = "ANN-E021";
/// `migration.required` without `migration.tag`.
pub const MIGRATION_TAG_MISSING: &str = "ANN-E030";
/// `migration.tag` isn't one of the repository's tags.
pub const MIGRATION_TAG_UNKNOWN: &str = "ANN-E031";

/// `conditions`, `any` or `all` isn't a list.
pub const NOT_A_LIST: &str = "ANN-C001";
/// A condition isn't a mapping.
pub const NOT_A_MAPPING: &str = "ANN-C002";
/// A condition has no kind, or more than one.
pub const KIND_COUNT: &str = "ANN-C003";
/// A condition's key isn't a kind.
pub const UNKNOWN_KIND: &str = "ANN-C004";
/// An empty `any`, `all`, `not` or value.
pub const EMPTY: &str = "ANN-C005";
/// A condition nested past the depth limit.
pub const TOO_DEEP: &str = "ANN-C006";
/// More conditions in an entry than the limit.
pub const TOO_MANY: &str = "ANN-C007";
/// A value isn't a string.
pub const NOT_A_STRING: &str = "ANN-C010";
/// A path isn't absolute and doesn't start with a placeholder.
pub const NOT_ABSOLUTE: &str = "ANN-C020";
/// A path has an empty component.
pub const EMPTY_COMPONENT: &str = "ANN-C021";
/// A path has a `.` or `..` component.
pub const DOT_COMPONENT: &str = "ANN-C022";
/// A first component of a placeholder's shape that isn't one.
pub const UNKNOWN_PLACEHOLDER: &str = "ANN-C023";
/// A placeholder after the first component.
pub const MISPLACED_PLACEHOLDER: &str = "ANN-C024";
/// A role's name isn't a role name.
pub const ROLE_NAME: &str = "ANN-C025";
/// A path or pattern longer than the limit.
pub const VALUE_TOO_LONG: &str = "ANN-C026";
/// A component longer than the limit.
pub const COMPONENT_TOO_LONG: &str = "ANN-C027";
/// A regex component doesn't compile.
pub const REGEX_INVALID: &str = "ANN-C030";
/// A regex component compiles past the size limit.
pub const REGEX_TOO_BIG: &str = "ANN-C031";
/// A regex component nests past the nesting limit.
pub const REGEX_TOO_DEEP: &str = "ANN-C032";
/// A pattern with no regex component: use `folder` or `file`.
pub const LITERAL_PATTERN: &str = "ANN-C040";
/// A role named has no metadata sb can read.
pub const ROLE_UNKNOWN: &str = "ANN-C050";
/// A `variable` value isn't a variable name.
pub const VARIABLE_NAME: &str = "ANN-C060";

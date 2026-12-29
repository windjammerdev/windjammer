### Fixed
- **W0012 and `wj fix` leave a file alone when it declares its own `as_str`.** In such a file, `.as_str()` calls that method, not the string conversion. Removing the call, as the lint suggested and `wj fix` did, changed what the program meant (`std/http.wj`'s `HttpMethod::to_string`, for example).

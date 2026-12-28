### Fixed
- **A type named `Box` is what its declaration says.** A program's own `Box<T>` answers for itself (valid programs were refused with WJ0208 and WJ0051), and a `std::boxed::Box<dyn Trait>` parameter is passed by value as `Box<dyn Trait>` is.

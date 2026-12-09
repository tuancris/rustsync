# RustSync

Đồng bộ thư mục hai chiều giữa các thiết bị qua mạng, không cần tài khoản hay máy chủ lưu tệp. [Tải RustSync](https://github.com/tuancris/rustsync/releases) · [Tài liệu kỹ thuật tiếng Anh](README.md)

![Giao diện RustSync trên Windows với ba thư mục đồng bộ mẫu](docs/screenshots/windows-folders.png)

<details>
<summary>Xem màn hình Cài đặt trên Windows</summary>

![Ngôn ngữ, cập nhật và thông tin thiết bị trong Cài đặt RustSync](docs/screenshots/windows-settings.png)

</details>

## Dùng thử

1. Mở **Thiết bị** ở cả hai máy. Tạo mã ghép đôi ở máy thứ nhất và nhập mã trên máy thứ hai. Mã hết hạn sau 10 phút.
2. Trên máy thứ nhất chọn **Thư mục → Thêm thư mục**. Chọn thư mục, bấm **Chia sẻ** và chọn thiết bị.
3. Chấp nhận lời mời trên thiết bị nhận. Giữ ứng dụng Android mở khi đồng bộ.
4. Thử bằng một thư mục nhỏ. Kiểm tra tệp đã nhận trong **Thư mục** và theo dõi sự kiện ở **Hoạt động**.

Android lưu bản sao trong vùng dữ liệu riêng của RustSync. Dùng **Nhập tệp** để đưa tệp vào thư mục và **Xuất tệp** để lưu ra ngoài. Hãy xuất tệp cần giữ trước khi gỡ app Android.

Máy tính vẫn đồng bộ khi đóng cửa sổ. Dùng **Thoát** ở khay hệ thống Windows hoặc thanh menu macOS để dừng hẳn. Các thông báo cập nhật trên desktop nằm trong **Cài đặt**.

Hai thiết bị có thể kết nối trực tiếp trong LAN. Qua Internet, iroh có thể hỗ trợ tìm địa chỉ hoặc chuyển tiếp lưu lượng đã mã hóa. Các bản tệp xung đột được giữ để bạn kiểm tra. Tệp bị xóa hoặc thay thế do đồng bộ được giữ tối đa 30 ngày trong **Khôi phục**. Hãy thử bản preview bằng dữ liệu mẫu và giữ bản sao riêng cho tệp quan trọng.

## Nhận thư mục chia sẻ

Trên Windows và macOS, chọn nơi lưu khi bấm **Nhận**. Nếu điện thoại chia sẻ thư mục `test` chứa ảnh, ảnh sẽ nằm trong thư mục con `test` tại nơi bạn chọn. Nếu tên đã được dùng, RustSync chọn tên còn trống như `test (2)`. Trên Android, thư mục nhận được lưu trong bộ nhớ riêng của ứng dụng và có thể xuất tệp ra ngoài.

## Bản cài

- Windows x64 — bản cài `.exe` hoặc bản portable.
- macOS 12 trở lên — `.dmg` cho Apple silicon và Intel.
- Android 8 trở lên — `.apk` cho thiết bị ARM64.
